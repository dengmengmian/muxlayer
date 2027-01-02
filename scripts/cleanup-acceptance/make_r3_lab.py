#!/usr/bin/env python3
"""Create the isolated R3–Final lab fixtures (only inside /tmp/muxlayer-cleanup-r3-final-*)."""
import os
import plistlib
import random
import shutil
import subprocess
import sys
import time
from pathlib import Path

LAB = Path(os.environ["R3_LAB"]).resolve()
assert str(LAB).startswith("/private/tmp/muxlayer-cleanup-r3-final-") or str(LAB).startswith("/tmp/muxlayer-cleanup-r3-final-") or str(LAB).startswith("/private/tmp/muxlayer-r9-a-final-"), LAB
HOME = LAB / "lab/home"
TMP = LAB / "lab/tmp"
APPS = HOME / "Applications"
EXTRA = LAB / "lab/extra-apps"
SCAN = LAB / "lab/scan"
LIB = HOME / "Library"
NOW = time.time()
OLD = NOW - 10 * 86400


def write(path: Path, data: bytes):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def write_text(path: Path, text: str):
    write(path, text.encode())


def touch_old(path: Path, t=OLD):
    os.utime(path, (t, t))


def make_app(directory: Path, name: str, bid: str, bundle_extra: bytes = 0, components=None):
    bundle = directory / f"{name}.app"
    contents = bundle / "Contents"
    plist = {
        "CFBundleName": name,
        "CFBundleDisplayName": name,
        "CFBundleIdentifier": bid,
        "CFBundleShortVersionString": "1.2.3",
        "CFBundleVersion": "100",
        "CFBundleExecutable": name,
        "CFBundlePackageType": "APPL",
    }
    (contents / "MacOS").mkdir(parents=True, exist_ok=True)
    with open(contents / "Info.plist", "wb") as f:
        plistlib.dump(plist, f)
    exe = contents / "MacOS" / name
    exe.write_text("#!/bin/sh\nexit 0\n")
    exe.chmod(0o755)
    if bundle_extra:
        write(contents / "Resources/bundle-data.bin", bytes([7]) * bundle_extra)
    # optional Components/Library/LaunchDaemons/...
    if components:
        for rel, content in components.items():
            write_text(bundle / rel, content)
    return bundle


def make_fixtures():
    for d in [
        HOME / "Documents",
        HOME / "Downloads",
        HOME / "Desktop",
        HOME / "Pictures",
        HOME / "Music",
        HOME / "Movies",
        LIB / "Caches",
        LIB / "Logs/DiagnosticReports",
        LIB / "Preferences",
        LIB / "Application Support",
        LIB / "Containers",
        LIB / "Group Containers",
        LIB / "LaunchAgents",
        LIB / "Saved Application State",
        LIB / "HTTPStorages",
        LIB / "WebKit",
        LIB / "Application Scripts",
        LIB / "Application Support/Google/Chrome/Default",
        LIB / "Application Support/Google/Chrome/Profile 1",
        LIB / "Application Support/Chromium/Default",
        LIB / "Application Support/Microsoft Edge/Default",
        LIB / "Application Support/BraveSoftware/Brave-Browser/Default",
        LIB / "Caches/Firefox/Profiles/p1/cache2",
        LIB / "Caches/Firefox/Profiles/p1/startupCache",
        LIB / "Application Support/Firefox/Profiles/p1",
        HOME / ".Trash",
        TMP,
        APPS,
        EXTRA,
        SCAN / "tree",
        SCAN / "large",
        SCAN / "dupes",
    ]:
        d.mkdir(parents=True, exist_ok=True)

    # ---------------- Applications ----------------
    alpha = make_app(APPS, "Alpha", "com.test.alpha", bundle_extra=200_000)
    # Beta uses same display name as Alpha but a different bundle id.
    beta_dir = APPS / "Beta.app"
    (beta_dir / "Contents/MacOS").mkdir(parents=True, exist_ok=True)
    with open(beta_dir / "Contents/Info.plist", "wb") as f:
        plistlib.dump(
            {
                "CFBundleName": "Alpha",
                "CFBundleDisplayName": "Alpha",
                "CFBundleIdentifier": "com.test.beta",
                "CFBundleShortVersionString": "2.0",
                "CFBundleExecutable": "Beta",
                "CFBundlePackageType": "APPL",
            },
            f,
        )
    write_text(beta_dir / "Contents/MacOS/Beta", "#!/bin/sh\nexit 0\n")
    (beta_dir / "Contents/MacOS/Beta").chmod(0o755)
    gamma = make_app(
        APPS,
        "Gamma",
        "com.test.gamma",
        bundle_extra=50_000,
        components={
            "Contents/Library/LaunchDaemons/com.test.gamma.daemon.plist":
                "<plist><dict><key>Label</key><string>com.test.gamma.daemon</string>"
                "<key>ProgramArguments</key><array><string>/bin/echo</string></array></dict></plist>",
            "Contents/Library/LoginItems/GammaHelper.app/Contents/Info.plist":
                "<plist><dict><key>CFBundleIdentifier</key><string>com.test.gamma.helper</string>"
                "<key>CFBundleName</key><string>GammaHelper</string></dict></plist>",
        },
    )
    make_app(APPS, "Vault", "com.1password.test", bundle_extra=10_000)
    # Ad-hoc signed app with an exclusive application group (verified by codesign).
    dock = make_app(APPS, "DocDemo", "com.test.docdemo", bundle_extra=20_000)
    # Running demo: AppleScript applet registered with LaunchServices.
    running = APPS / "RunningDemo.app"
    r = subprocess.run(
        ["/usr/bin/osacompile", "-o", str(running), "-e", "delay 3600"],
        capture_output=True, text=True,
    )
    if r.returncode == 0 and (running / "Contents/Info.plist").exists():
        with open(running / "Contents/Info.plist", "rb") as f:
            p = plistlib.load(f)
        p["CFBundleIdentifier"] = "com.test.running"
        p["CFBundleName"] = "RunningDemo"
        p["LSUIElement"] = True
        with open(running / "Contents/Info.plist", "wb") as f:
            plistlib.dump(p, f)
    else:
        print("WARN: osacompile failed for RunningDemo:", r.stderr[-300:])
    make_app(EXTRA, "ExtraApp", "com.test.extra", bundle_extra=30_000)

    # ---------------- R3 association data for Alpha ----------------
    write(LIB / "Caches/com.test.alpha/big.cache", bytes([1]) * 60_000)
    write(LIB / "Caches/com.test.beta/beta.cache", bytes([2]) * 40_000)
    write(LIB / "Logs/com.test.alpha/old.log", b"old log line\n")
    touch_old(LIB / "Logs/com.test.alpha/old.log")
    write(LIB / "Logs/com.test.alpha/active.log", b"active log\n")
    write(LIB / "HTTPStorages/com.test.alpha/store.bin", bytes([3]) * 4096)
    write(LIB / "WebKit/com.test.alpha/site.bin", bytes([4]) * 4096)
    write(LIB / "Preferences/com.test.alpha.plist", b"<plist><dict/></plist>")
    write(LIB / "Saved Application State/com.test.alpha.savedState/window.data", b"state")
    write(LIB / "Application Support/com.test.alpha/data.db", bytes([5]) * 9000)
    write(LIB / "Application Scripts/com.test.alpha/script.sh", b"#!/bin/sh\n")
    write(
        LIB / "Containers/com.test.alpha/.com.apple.containermanagerd.metadata.plist",
        b"<plist><dict><key>MCMMetadataIdentifier</key><string>com.test.alpha</string></dict></plist>",
    )
    write(LIB / "Containers/com.test.alpha/Documents/note.txt", b"private note")
    write(
        LIB / "Group Containers/group.test.exclusive/only.db",
        b"<plist><dict><key>MCMMetadataIdentifier</key><string>group.test.exclusive</string></dict></plist>",
    )
    write(LIB / "Group Containers/group.test.exclusive/data.bin", bytes([6]) * 5000)
    write(LIB / "Application Support/AlphaNotes/settings.json", b"{}")
    write(LIB / "Application Support/UnrelatedTool/settings.json", b"{}")
    write_text(
        LIB / "LaunchAgents/com.test.alpha.agent.plist",
        f"<plist><dict><key>Label</key><string>com.test.alpha.agent</string>"
        f"<key>ProgramArguments</key><array><string>{alpha}/Contents/MacOS/Alpha</string></array>"
        f"<key>RunAtLoad</key><true/></dict></plist>",
    )
    # Exclusive group container demo app gets ad-hoc signature + entitlements if possible.
    ent = LAB / "lab/ent-exclusive.plist"
    with open(ent, "wb") as f:
        plistlib.dump(
            {
                "com.apple.security.application-groups": ["group.test.exclusive"],
            },
            f,
        )
    subprocess.run(
        ["/usr/bin/codesign", "--force", "--sign", "-", "--entitlements", str(ent), str(dock)],
        capture_output=True,
    )

    # ---------------- R4 smart cleanup ----------------
    write(LIB / "Caches/com.test.running/running.cache", bytes([8]) * 20_000)
    write(LIB / "Caches/com.1password.test/vault.bin", bytes([9]) * 10_000)
    write(LIB / "Caches/Homebrew/downloads/bottle.tar.gz", bytes([10]) * 12_000)
    write(LIB / "Caches/com.apple.unlisted/system.bin", bytes([11]) * 10_000)
    write(LIB / "Caches/com.gone.oldapp/left.bin", bytes([12]) * 9000)
    write(LIB / "Preferences/com.gone.oldapp.plist", b"<plist><dict/></plist>")
    write(
        LIB / "Containers/com.gone.oldapp/.com.apple.containermanagerd.metadata.plist",
        b"<plist><dict><key>MCMMetadataIdentifier</key><string>com.gone.oldapp</string></dict></plist>",
    )
    write(LIB / "Containers/com.gone.oldapp/data.bin", bytes([13]) * 7000)
    write(LIB / "Logs/DiagnosticReports/old.ips", b"crash")
    touch_old(LIB / "Logs/DiagnosticReports/old.ips")
    write(LIB / "Logs/DiagnosticReports/new.ips", b"fresh crash")
    write(LIB / "Logs/DiagnosticReports/note.txt", b"not a crash")
    touch_old(LIB / "Logs/DiagnosticReports/note.txt")
    # temp fixtures
    write(TMP / "old.tmp", b"old temp data")
    touch_old(TMP / "old.tmp")
    write(TMP / "new.tmp", b"fresh temp")
    old_dir = TMP / "old-dir"
    write(old_dir / "inner.bin", bytes([14]) * 6000)
    touch_old(old_dir / "inner.bin", OLD - 30 * 86400)
    touch_old(old_dir, OLD - 30 * 86400)
    new_dir = TMP / "new-dir"
    write(new_dir / "inner.bin", b"recent")
    touch_old(new_dir / "inner.bin", OLD - 30 * 86400)
    # browser fixtures
    chrome_default = LIB / "Application Support/Google/Chrome/Default"
    chrome_p1 = LIB / "Application Support/Google/Chrome/Profile 1"
    for profile in [chrome_default, chrome_p1]:
        write(profile / "Cache/data_0", bytes([15]) * 8000)
        write(profile / "Code Cache/js/a", bytes([16]) * 4000)
        write(profile / "GPUCache/gpu", bytes([17]) * 2000)
        write(profile / "Cookies", b"cookies")
        write(profile / "Login Data", b"logins")
        write(profile / "History", b"history")
        write(profile / "Bookmarks", b"bookmarks")
        write(profile / "Local Storage/leveldb/db", b"localstorage")
        write(profile / "IndexedDB/idb/data", b"idb")
        write(profile / "Session Storage/session", b"session")
        write(profile / "Extensions/ext/state", b"ext")
    for rel in ["Chromium/Default", "Microsoft Edge/Default", "BraveSoftware/Brave-Browser/Default"]:
        prof = LIB / "Application Support" / rel
        write(prof / "Cache/data_0", bytes([15]) * 6000)
        write(prof / "Code Cache/js/a", bytes([16]) * 3000)
        write(prof / "Cookies", b"cookies")
    write(LIB / "Caches/Firefox/Profiles/p1/cache2/entries/a", bytes([18]) * 5000)
    write(LIB / "Caches/Firefox/Profiles/p1/startupCache/b", bytes([19]) * 2000)
    write(LIB / "Application Support/Firefox/Profiles/p1/cookies.sqlite", b"cookies")
    write(LIB / "Application Support/Firefox/Profiles/p1/prefs.js", b"prefs")
    # installers
    write(HOME / "Downloads/app-setup.dmg", bytes([20]) * 3000)
    write(HOME / "Downloads/tool.pkg", bytes([21]) * 3000)
    write(HOME / "Downloads/archive.zip", b"zip")
    write(HOME / "Downloads/notes.txt", b"notes")
    # trash
    write(HOME / ".Trash/trashed.bin", bytes([22]) * 8000)
    write(HOME / ".Trash/trashed-dir/file.bin", bytes([23]) * 4000)
    # leftover launch agent
    write_text(
        LIB / "LaunchAgents/com.ghost.leftover.plist",
        "<plist><dict><key>Label</key><string>com.ghost.leftover</string>"
        "<key>ProgramArguments</key><array><string>/Applications/GhostLeftover.app/Contents/MacOS/GhostLeftover</string></array></dict></plist>",
    )
    # startup fixtures
    write_text(
        LIB / "LaunchAgents/com.test.orphan.agent.plist",
        "<plist><dict><key>Label</key><string>com.test.orphan.agent</string>"
        "<key>ProgramArguments</key><array><string>/Applications/Phantom.app/Contents/MacOS/Phantom</string></array></dict></plist>",
    )
    write_text(LIB / "LaunchAgents/com.test.bad.plist", "not a plist")

    # ---------------- disk analysis tree ----------------
    tree = SCAN / "tree"
    write(tree / "docs/report.pdf", bytes([30]) * 200_000)
    write(tree / "docs/中文资料/说明 文档.txt", bytes([31]) * 20_000)
    write(tree / "media/demo-video.mp4", bytes([32]) * 800_000)
    write(tree / "media/photo.heic", bytes([33]) * 300_000)
    write(tree / "Caches/blob.cache", bytes([34]) * 250_000)
    write(tree / "logs/app.log", bytes([35]) * 60_000)
    write_text(tree / "project/Cargo.toml", "[package]\nname = \"demo\"\n")
    write(tree / "project/src/main.rs", bytes([36]) * 40_000)
    write(tree / "apps/Demo.app/Contents/data.bin", bytes([37]) * 300_000)
    write(tree / "siblings/a.bin", bytes([38]) * 100_000)
    os.link(tree / "siblings/a.bin", tree / "siblings/a-hardlink.bin")
    # sparse 8 MiB
    with open(tree / "sparse.img", "wb") as f:
        f.truncate(8 * 1024 * 1024)
    (tree / "empty-dir").mkdir(parents=True, exist_ok=True)
    write(LAB / "lab/outside-secret.bin", bytes([39]) * 400_000)
    if not (tree / "escape-dir").exists():
        os.symlink(LAB / "lab", tree / "escape-dir")
    if not (tree / "loop").exists():
        os.symlink(tree, tree / "loop")
    deep = tree / "deep"
    for i in range(12):
        deep = deep / f"level-{i}"
    write(deep / "leaf.bin", bytes([40]) * 15_000)
    # many siblings to exercise pagination (>200 children)
    many = tree / "many"
    for i in range(230):
        write(many / f"dir-{i:03}/f.bin", bytes([41 + i % 20]) * (2000 + i * 10))
    locked = tree / "locked-dir"
    locked.mkdir(parents=True, exist_ok=True)
    write(locked / "hidden.bin", bytes([42]) * 5000)
    os.chmod(locked, 0)
    # cancel tree: 30k tiny files for a longer-running scan
    cancel_tree = SCAN / "cancel-tree"
    for d in range(150):
        folder = cancel_tree / f"c{d:03}"
        folder.mkdir(parents=True, exist_ok=True)
        for f in range(200):
            (folder / f"f{f:03}").write_bytes(b"x")

    # ---------------- large files ----------------
    large = SCAN / "large"
    write(large / "big-video.mp4", bytes([50]) * (2 * 1024 * 1024))
    write(large / "photos/album.heic", bytes([51]) * (1200 * 1024))
    with open(large / "sparse.img", "wb") as f:
        f.truncate(6 * 1024 * 1024)
    write(large / "protected/db.sqlite", bytes([52]) * (1500 * 1024))
    write(large / "protected/disk.qcow2", bytes([53]) * (1600 * 1024))
    write(large / "App.app/Contents/bigdata.bin", bytes([54]) * (2 * 1024 * 1024))
    write(large / "node_modules/pkg/big.js", bytes([55]) * (2 * 1024 * 1024))
    write(large / ".git/objects/big", bytes([56]) * (2 * 1024 * 1024))
    write(large / "exact-1mb.bin", bytes([57]) * (1024 * 1024))
    write(large / "just-below.bin", bytes([58]) * (1024 * 1024 - 1))
    write(large / "repo/.git/HEAD", b"ref: refs/heads/main\n")
    write(large / "repo/src/lib.rs", bytes([59]) * (1100 * 1024))
    write(large / "repo/artifact.bin", bytes([60]) * (1000 * 1024))
    write(HOME / "Documents/Report.pdf", bytes([61]) * (1300 * 1024))
    write(HOME / "Downloads/old-setup.dmg", bytes([62]) * (1150 * 1024))
    write(LIB / "Application Support/Docker/disk.img", bytes([63]) * (1700 * 1024))
    write(LIB / "Caches/huge.cache", bytes([64]) * (1900 * 1024))

    # ---------------- duplicates ----------------
    rng = random.Random(424242)
    dupes = SCAN / "dupes"

    def blob(n: int, seed: int) -> bytes:
        r = random.Random(seed)
        return r.randbytes(n)

    three = blob(1_500_000, 1)
    write(dupes / "g1/alpha.bin", three)
    write(dupes / "g2/beta-copy.bin", three)
    write(dupes / "g3/gamma.bin", three)
    # older mtime on g1 so it is recommended keep
    touch_old(dupes / "g1/alpha.bin", OLD - 3600)
    two = blob(1_048_576, 2)
    write(dupes / "folderA/notes.txt", two)
    write(dupes / "folderB/notes-renamed.txt", two)
    # same name different content
    write(dupes / "n1/same.bin", blob(1_048_576, 3))
    write(dupes / "n2/same.bin", blob(1_048_576, 4))
    # same size different content
    write(dupes / "s1/x.bin", blob(1_200_000, 5))
    write(dupes / "s2/y.bin", blob(1_200_000, 6))
    # same head/tail, different middle
    h1 = bytearray(b"\x07" * 1_100_000)
    h2 = bytearray(h1)
    h2[550_000] = 9
    write(dupes / "h1/h.bin", bytes(h1))
    write(dupes / "h2/h.bin", bytes(h2))
    # quick-fingerprint collision: same head/mid-sample/tail, differ outside samples
    q1 = bytearray(b"\x05" * 1_200_000)
    q2 = bytearray(q1)
    q1[300_000] = 1
    q2[300_000] = 2
    write(dupes / "q1/q.bin", bytes(q1))
    write(dupes / "q2/q.bin", bytes(q2))
    # hardlinks
    write(dupes / "hl/orig.bin", blob(1_100_000, 7))
    os.link(dupes / "hl/orig.bin", dupes / "hl/link.bin")
    # empty files
    write(dupes / "e1/empty1", b"")
    write(dupes / "e2/empty2", b"")
    # package / git / node_modules internals
    inner = blob(1_050_000, 8)
    write(dupes / "Package.app/Contents/a.bin", inner)
    write(dupes / "Package.app/Contents/b.bin", inner)
    write(dupes / "repo/.git/objects/a", inner)
    write(dupes / "repo/.git/objects/b", inner)
    write(dupes / "node_modules/pkg/a.js", inner)
    write(dupes / "node_modules/pkg/b.js", inner)
    # protected files (.env)
    write(dupes / "secret1/.env", b"SECRET=lab\nSECRET=lab\n")
    write(dupes / "secret2/.env", b"SECRET=lab\nSECRET=lab\n")
    # databases
    write(dupes / "db1/data.sqlite", blob(1_060_000, 9))
    write(dupes / "db2/data.sqlite", blob(1_060_000, 9))
    # symlink to a group member
    os.symlink(dupes / "g1/alpha.bin", dupes / "link-to-group.bin")
    # user document duplicates (home/Documents)
    doc = blob(1_040_000, 10)
    write(HOME / "Documents/docA.pdf", doc)
    write(HOME / "Documents/archive/docB.pdf", doc)
    # outside sentinel
    write(LAB / "outside-secret.txt", b"do-not-touch")

    print("LAB", LAB)


if __name__ == "__main__":
    if "--clean" in sys.argv and LAB.exists():
        # restore locked dir permission before removal
        locked = SCAN / "tree/locked-dir"
        if locked.exists():
            os.chmod(locked, 0o755)
        shutil.rmtree(LAB, ignore_errors=True)
    make_fixtures()