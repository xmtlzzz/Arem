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
        if line.startswith(('| File |', '| Folder |'))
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


if __name__ == '__main__':
    unittest.main()
