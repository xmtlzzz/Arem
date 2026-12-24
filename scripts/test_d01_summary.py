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


def module_rows(out):
    header = None
    rows = []
    for line in out.splitlines():
        if line.startswith('| product |'):
            header = [c.strip() for c in line.strip('|').split('|')]
            continue
        if header is None:
            continue
        if line.startswith('| ---'):
            continue
        if not line.startswith('|'):
            break
        cells = [c.strip() for c in line.strip('|').split('|')]
        rows.append(dict(zip(header, cells)))
    return rows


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
        self.assertNotIn('preloaded', out)
        self.assertNotIn('Correlation only', out)

    def test_custom_first_has_its_own_median(self):
        out, normal = run([
            {'valid': True, 'file_mode': 'Normal', 'pixel_change_ms': 200},
            {'valid': True, 'file_mode': 'CustomFirst', 'pixel_change_ms': 20},
        ])
        self.assertEqual(normal[0][6], '200.000')
        self.assertIn('| File (CustomFirst) |', out)

    def test_rejects_interrupted_capture(self):
        result = subprocess.run(
            [sys.executable, str(Path(__file__).with_name('summarize-d01.py')), '-'],
            input=json.dumps({'complete': False, 'samples': [{'valid': True}]}),
            capture_output=True, text=True,
        )
        self.assertEqual(result.returncode, 2)
        self.assertIn('interrupted benchmark', result.stderr)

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

    def test_cold_module_mixed_samples_and_missing_values(self):
        base = {'scene': 'File', 'file_mode': 'Fast', 'product': 'arem_runtime',
                'build_label': 'b1', 'state': 'cold', 'valid': True}
        out, _ = run([
            {**base, 'shell_query_to_probe_ms': 10,
             'third_party_before': ['bdz.dll'], 'third_party_after': ['bdz.dll']},
            {**base, 'shell_query_to_probe_ms': 30,
             'third_party_before': ['filesync.dll'], 'third_party_after': ['bdz.dll']},
            {**base, 'shell_query_to_probe_ms': 50,
             'third_party_before': ['filesync.dll'], 'third_party_after': ['filesync.dll']},
            {**base, 'third_party_before': ['bdz.dll'], 'third_party_after': ['bdz.dll']},
            {**base, 'shell_query_to_probe_ms': 0,
             'third_party_before': [], 'third_party_after': ['bdz.dll']},
            {**base, 'shell_query_to_probe_ms': 0,
             'third_party_before': [], 'third_party_after': []},
            {**base, 'third_party_before': [], 'third_party_after': []},
            {**base, 'state': 'warm_reuse', 'shell_query_to_probe_ms': 999,
             'third_party_before': ['bdz.dll'], 'third_party_after': ['bdz.dll']},
            {**base, 'valid': False, 'shell_query_to_probe_ms': 999,
             'third_party_before': [], 'third_party_after': ['bdz.dll']},
            {**base, 'shell_query_to_probe_ms': 999,
             'third_party_before': None, 'third_party_after': ['bdz.dll']},
        ])
        rows = {
            (r['product'], r['state'], r['module'].lower()): r
            for r in module_rows(out)
        }
        bdz = rows[('arem_runtime', 'cold', 'bdz.dll')]
        self.assertEqual([
            bdz['cold paired valid'],
            bdz['preloaded n'], bdz['preloaded shell_query_to_probe_ms median'],
            bdz['preloaded shell_query_to_probe_ms valid'],
            bdz['first loaded n'], bdz['first loaded shell_query_to_probe_ms median'],
            bdz['first loaded shell_query_to_probe_ms valid'],
            bdz['absent n'], bdz['absent shell_query_to_probe_ms median'],
            bdz['absent shell_query_to_probe_ms valid'],
            bdz['with module shell_query_to_probe_ms median'],
            bdz['with module shell_query_to_probe_ms valid'],
            bdz['without module shell_query_to_probe_ms median'],
            bdz['with-without shell_query_to_probe_ms median diff (ms)'],
        ], [
            '7',
            '2', '10.000', '1',
            '2', '15.000', '2',
            '3', '25.000', '2',
            '10.000', '3',
            '25.000', '-15.000',
        ])
        filesync = rows[('arem_runtime', 'cold', 'filesync.dll')]
        self.assertEqual([
            filesync['preloaded n'],
            filesync['preloaded shell_query_to_probe_ms median'],
            filesync['preloaded shell_query_to_probe_ms valid'],
            filesync['absent n'],
            filesync['absent shell_query_to_probe_ms median'],
            filesync['absent shell_query_to_probe_ms valid'],
        ], ['2', '40.000', '2', '5', '0.000', '3'])
        warm = rows[('arem_runtime', 'warm_reuse', 'bdz.dll')]
        self.assertEqual([
            warm['cold paired valid'],
            warm['preloaded n'],
            warm['preloaded shell_query_to_probe_ms median'],
            warm['preloaded shell_query_to_probe_ms valid'],
            warm['first loaded n'],
            warm['absent n'],
            warm['with module shell_query_to_probe_ms median'],
            warm['without module shell_query_to_probe_ms median'],
            warm['with-without shell_query_to_probe_ms median diff (ms)'],
        ], ['0', '0', '-', '0', '0', '0', '-', '-', '-'])
        self.assertIn('Correlation only', out)

    def test_cold_module_missing_query_is_dash_not_zero(self):
        base = {'scene': 'Folder', 'product': 'arem_runtime', 'build_label': 'b1',
                'state': 'cold', 'valid': True}
        out, _ = run([
            {**base, 'third_party_before': ['bdz.dll'], 'third_party_after': ['bdz.dll']},
            {**base, 'third_party_before': [], 'third_party_after': []},
            {**base, 'shell_query_to_probe_ms': None,
             'third_party_before': [], 'third_party_after': ['bdz.dll']},
            {**base, 'shell_query_to_probe_ms': 999,
             'third_party_before': None, 'third_party_after': ['bdz.dll']},
        ])
        row = module_rows(out)[0]
        self.assertEqual([
            row['cold paired valid'],
            row['preloaded n'], row['preloaded shell_query_to_probe_ms median'],
            row['preloaded shell_query_to_probe_ms valid'],
            row['first loaded n'], row['first loaded shell_query_to_probe_ms median'],
            row['first loaded shell_query_to_probe_ms valid'],
            row['absent n'], row['absent shell_query_to_probe_ms median'],
            row['absent shell_query_to_probe_ms valid'],
            row['with module shell_query_to_probe_ms median'],
            row['with module shell_query_to_probe_ms valid'],
            row['without module shell_query_to_probe_ms median'],
            row['with-without shell_query_to_probe_ms median diff (ms)'],
        ], ['3', '1', '-', '0', '1', '-', '0', '1', '-', '0', '-', '0', '-', '-'])
        self.assertNotIn('0.000', row.values())
        self.assertNotIn('0 ms', out)


if __name__ == '__main__':
    unittest.main()
