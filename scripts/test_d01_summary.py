import json
import subprocess
import sys
import unittest
from pathlib import Path


def run(rows):
    out = subprocess.run(
        [sys.executable, str(Path(__file__).with_name('summarize-d01.py')), '-'],
        input=json.dumps({'samples': rows}),
        capture_output=True, text=True, check=True,
    ).stdout
    data = [
        [cell.strip() for cell in line.split('|')]
        for line in out.splitlines()
        if line.startswith(('| File |', '| Folder |', '| Png |', '| Zip |', '| Exe |', '| Background |'))
    ]
    return out, data


class SummaryTest(unittest.TestCase):
    def test_default_scene_and_ignored_invalid(self):
        out, data = run([
            {'valid': True, 'pixel_change_ms': 10, 'shell_query_to_probe_ms': 3},
            {'valid': True, 'pixel_change_ms': 30, 'shell_query_to_probe_ms': 6},
            {'valid': False, 'pixel_change_ms': 999, 'shell_query_to_probe_ms': 999},
        ])
        self.assertEqual(len(data), 1)
        row = data[0]
        self.assertEqual((row[1], row[5], row[6], row[7], row[14]),
                         ('File', '2/3', '20.000', '30.000', '25.00%'))

    def test_scene_groups_zero_denominator_missing_coverage_and_private_note(self):
        out, data = run([
            {'scene': 'File', 'valid': True, 'pixel_change_ms': 0,
             'shell_query_to_probe_ms': 6, 'private_note': 'PRIVATE_NOTE_LEAK'},
            {'scene': 'Folder', 'valid': True, 'pixel_change_ms': 40,
             'private_note': 'PRIVATE_NOTE_LEAK'},
        ])
        self.assertEqual([row[1] for row in data], ['File', 'Folder'])
        self.assertEqual((data[0][6], data[0][7], data[0][14], data[0][15]),
                         ('0.000', '0.000', '-', '0/1'))
        self.assertEqual((data[1][6], data[1][7], data[1][12], data[1][14], data[1][15]),
                         ('40.000', '40.000', '-', '-', '0/1'))
        self.assertNotIn('PRIVATE_NOTE_LEAK', out)

    def test_cpu_fields_scene_groups(self):
        out, data = run([
            {'scene': 'Png', 'valid': True, 'pixel_change_ms': 10,
             'owner_thread_cpu_ms': 0, 'explorer_cpu_ms': 500},
            {'scene': 'Png', 'valid': True, 'owner_thread_cpu_ms': -1,
             'explorer_cpu_ms': True},
            {'scene': 'Zip', 'valid': True, 'owner_thread_cpu_ms': 10,
             'explorer_cpu_ms': float('nan')},
            {'scene': 'Exe', 'valid': False, 'owner_thread_cpu_ms': 99,
             'explorer_cpu_ms': 99},
            {'scene': 'Exe', 'valid': True, 'owner_thread_cpu_ms': 4,
             'explorer_cpu_ms': 6},
        ])
        self.assertEqual([row[1] for row in data], ['Exe', 'Png', 'Zip'])
        self.assertEqual((data[0][5], data[0][16:20]),
                         ('1/2', ['4.000', '1/1', '6.000', '1/1']))
        self.assertEqual(data[1][16:20], ['0.000', '1/2', '500.000', '1/2'])
        self.assertEqual(data[2][16:20], ['10.000', '1/1', '-', '0/1'])

    def test_file_mode_groups_and_old_display(self):
        out, data = run([
            {'scene': 'File', 'valid': True, 'pixel_change_ms': 10},
            {'scene': 'File', 'file_mode': 'Normal', 'valid': True, 'pixel_change_ms': 30},
            {'scene': 'File', 'file_mode': 'Fast', 'valid': True, 'pixel_change_ms': 100},
            {'scene': 'File', 'file_mode': 'Light', 'valid': True, 'pixel_change_ms': 200},
        ])
        data = [[c.strip() for c in line.split('|')] for line in out.splitlines()
                if line.startswith(('| File |', '| File (Fast) |', '| File (Light) |'))]
        self.assertEqual([(r[1], r[5], r[6]) for r in data],
                         [('File', '2/2', '20.000'), ('File (Fast)', '1/1', '100.000'),
                          ('File (Light)', '1/1', '200.000')])
        self.assertNotIn('Known third-party modules', out)

    def test_third_party_stats(self):
        base = {'scene': 'File', 'file_mode': 'Fast', 'product': 'arem_runtime',
                'build_label': 'b1', 'state': 'cold', 'valid': True}
        out, _ = run([
            {**base, 'pixel_change_ms': 10,
             'third_party_before': ['bdz.dll', 'C:\\secret\\FileSync.dll', 'bad.dll', 'bdz.dll.exe'],
             'third_party_after': ['BDZ.DLL', 'filesync.dll', 'safe/HRShell.dll',
                                   'C:\\secret\\badwhitelist.dll']},
            {**base, 'pixel_change_ms': 30, 'third_party_before': [], 'third_party_after': ['filesync.dll']},
            {**base, 'valid': False, 'pixel_change_ms': 999,
             'third_party_before': [], 'third_party_after': ['quark.dll']},
            {**base, 'pixel_change_ms': 999, 'third_party_before': None,
             'third_party_after': ['quark.dll']},
            {**base, 'product': 'windows_native', 'pixel_change_ms': 50,
             'third_party_before': [], 'third_party_after': ['QuarkCloud.dll', 'bdz.dll']},
        ])
        stats = {
            (r[1], r[5].lower()): (r[2], r[3], r[4], r[6], r[7])
            for line in out.splitlines()
            if line.startswith(('| arem_runtime |', '| windows_native |'))
            for r in [[c.strip() for c in line.split('|')]]
        }
        self.assertEqual(stats, {
            ('arem_runtime', 'bdz.dll'): ('File (Fast)', 'b1', 'cold', '0/2', '-'),
            ('arem_runtime', 'filesync.dll'): ('File (Fast)', 'b1', 'cold', '1/2', '30.000'),
            ('arem_runtime', 'hrshell.dll'): ('File (Fast)', 'b1', 'cold', '1/2', '10.000'),
            ('windows_native', 'bdz.dll'): ('File (Fast)', 'b1', 'cold', '1/1', '50.000'),
            ('windows_native', 'quarkcloud.dll'): ('File (Fast)', 'b1', 'cold', '1/1', '50.000'),
        })
        for leaked in ('secret', 'bad.dll', 'badwhitelist', 'bdz.dll.exe'):
            self.assertNotIn(leaked, out)


if __name__ == '__main__':
    unittest.main()
