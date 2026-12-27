#!/usr/bin/env python3
"""Regression tests for R9.1.2 performance harness path selection."""
import importlib.util
import pathlib
import unittest


SCRIPT = pathlib.Path(__file__).with_name("r9_1_2_perf_harness.py")
spec = importlib.util.spec_from_file_location("perf_harness", SCRIPT)
harness = importlib.util.module_from_spec(spec)
spec.loader.exec_module(harness)


class UdpPathTest(unittest.TestCase):
    def test_socks5_is_preferred_even_when_http_proxy_is_also_configured(self):
        self.assertEqual(harness.udp_path_selection(object(), object()), "socks5")
        self.assertEqual(harness.udp_path_selection(None, object()), "socks5")

    def test_http_only_proxy_does_not_silently_send_udp_direct(self):
        self.assertEqual(harness.udp_path_selection(object(), None), "unsupported")

    def test_no_proxy_uses_direct_udp(self):
        self.assertEqual(harness.udp_path_selection(None, None), "direct")


if __name__ == "__main__":
    unittest.main()