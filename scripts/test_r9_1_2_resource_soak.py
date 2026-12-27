#!/usr/bin/env python3
"""Regression tests for R9.1.2 resource soak parsing helpers."""
import importlib.util
import pathlib
import unittest


SCRIPT = pathlib.Path(__file__).with_name("r9_1_2_resource_soak.py")
spec = importlib.util.spec_from_file_location("resource_soak", SCRIPT)
soak = importlib.util.module_from_spec(spec)
spec.loader.exec_module(soak)


class FootprintParsingTest(unittest.TestCase):
    def test_footprint_lines_in_kb_mb_gb_are_parsed(self):
        self.assertEqual(soak.parse_footprint_kb("zsh [95237]: 64-bit    Footprint: 2864 KB (16384 bytes per page)"), 2864)
        self.assertEqual(soak.parse_footprint_kb("MuxLayer [123]: 64-bit    Footprint: 54 MB (16384 bytes per page)"), 54 * 1024)
        self.assertEqual(soak.parse_footprint_kb("Footprint: 2 GB (16384 bytes per page)"), 2 * 1024 * 1024)
        self.assertIsNone(soak.parse_footprint_kb("no footprint line"))


class CoalitionParsingTest(unittest.TestCase):
    SAMPLE = """
    pid = 13953 token=[sess=100022 pid=13953 uid:501]
    coalition: 87510  { 13953 14154 14227 20667 20952 20953 }
    185) "WebContent" ASN:0x0-0x1011010:
        pid = 20952 token=[sess=100022 pid=20952 uid:501]
    186) "Other" ASN:0x0-0x1011020:
        pid = 99999 token=[sess=100022 pid=99999 uid:501]
        coalition: 1 { 99999 }
    """
    def test_coalition_pids_are_associated_with_owning_pid(self):
        self.assertEqual(soak.parse_coalition_pids(self.SAMPLE, 13953), {13953, 14154, 14227, 20667, 20952, 20953})
        self.assertEqual(soak.parse_coalition_pids(self.SAMPLE, 99999), {99999})
        self.assertEqual(soak.parse_coalition_pids(self.SAMPLE, 12345), set())


class HeapParsingTest(unittest.TestCase):
    SAMPLE = """All zones: 179275 nodes (37376732 bytes)
   COUNT      BYTES       AVG   CLASS_NAME                                        TYPE    BINARY
   =====      =====       ===   ==========                                        ====    ======
   43289    2884160      66.6   CFString                                          ObjC    CoreFoundation
     439      35120      80.0   NETunnelProviderSession                           ObjC    NetworkExtension
     439      21072      48.0   NETunnelProviderSession._session (malloc)         C       NetworkExtension
     236      13280      56.3   CFString (Storage)                                C       CoreFoundation
"""
    def test_heap_counts_parse_nodes_and_exact_class_names(self):
        counts = soak.parse_heap_counts(self.SAMPLE)
        self.assertEqual(counts["allocated_instances"], 179275)
        self.assertEqual(counts["CFString"], 43289)
        self.assertEqual(counts["NETunnelProviderSession"], 439)


if __name__ == "__main__":
    unittest.main()