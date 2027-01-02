import importlib.util
import os
import unittest

_SPEC = importlib.util.spec_from_file_location(
    "a3_coverage_report",
    os.path.join(os.path.dirname(__file__), "a3_coverage_report.py"),
)
_COV = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(_COV)


def parts(path: str):
    # Same shape the report passes: absolute path split on "/", keeping the
    # leading empty component so joined paths start with "/".
    return path.split("/")


class ClassifyRootInvarianceTest(unittest.TestCase):
    def test_absolute_path_category_does_not_depend_on_scan_root(self):
        cases = {
            "/Users/u/Library/Application Support/App/data.bin": "app_data",
            "/Users/u/Library/Caches/App/cache.bin": "cache",
            "/Users/u/Library/Logs/App/run.log": "log",
            "/Users/u/Library/Developer/Xcode/DerivedData/x": "swift",
            "/Users/u/project/target/debug/app": "rust",
            "/Users/u/.gradle/caches/modules/x": "java",
            "/Users/u/Library/Containers/com.tencent.xin/Data/x": "cn_app",
            "/Users/u/Library/Application Support/Google/Chrome/x": "browser",
            "/Users/u/.ollama/models/x": "ai",
            "/Users/u/Documents/notes.md": "user",
            "/Users/u/tmp/x": "temp",
            "/Users/u/Library/Developer/unknown_leaf": "system",
        }
        for path, expected in cases.items():
            # Ancestor context above a narrower scan root may be missing; when
            # present in the absolute path, every scan root that contains the
            # same path must classify identically.
            self.assertEqual(
                _COV.classify(parts(path), "root", None),
                expected,
                f"absolute path classification mismatch for {path}",
            )

    def test_missing_ancestor_context_degrades_instead_of_guessing(self):
        # Scanning a subdirectory without its marker/category ancestor:
        # parent_cat="root" must not inherit a guessed ecosystem.
        self.assertEqual(
            _COV.classify(parts("/private/var/folders/aa/bb/T/work.bin"), "root", None),
            "temp",
        )
        self.assertEqual(
            _COV.classify(parts("/Users/u/empty_dir/item.bin"), "root", None),
            "unclassified",
        )

    def test_marker_evidence_still_applies_when_present_in_scope(self):
        self.assertEqual(
            _COV.classify(parts("/Users/u/proj/src/lib.rs"), "unclassified", "rust"),
            "rust",
        )


if __name__ == "__main__":
    unittest.main()
