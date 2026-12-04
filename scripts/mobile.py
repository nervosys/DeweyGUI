#!/usr/bin/env python3
"""Build, install and run a Dewey application on a phone.

What `tauri android build` / `tauri android dev` and their iOS counterparts do
for a Tauri project, for a Dewey one — without Gradle, Xcode projects or a
generated tree to keep in step. An APK is a zip with a manifest, a native
library and a signature, and the SDK's own build tools make each part.

    python scripts/mobile.py doctor
    python scripts/mobile.py android build  [--release] [--abi x86_64]
    python scripts/mobile.py android run    [--agent] [--logcat]
    python scripts/mobile.py ios run                     (macOS only; see below)

The application crate is `examples/mobile` unless `--manifest-path` names
another. It needs a library with `crate-type = ["cdylib", "rlib"]` that calls
`dewey::android_main!`, and may say who it is:

    [package.metadata.dewey.mobile]
    app_id = "com.example.notes"
    label = "Notes"
    min_sdk = 26            # optional
    target_sdk = 36         # optional
    permissions = ["POST_NOTIFICATIONS"]   # optional; android.permission.*
    deep_links = ["notes"]  # optional; notes://... opens the application

Android needs the SDK (platform-tools, build-tools, a platform) and the NDK,
found from ANDROID_HOME / ANDROID_NDK_HOME or the usual install locations, and
`cargo install cargo-ndk`. `doctor` says what is missing.

With a JDK (javac on PATH or under JAVA_HOME), the activity is
`scripts/android/DeweyActivity.java`: NativeActivity plus the callbacks it
drops, so a tap on a notification or a deep link reaches an application that
is already running, and dialogs work (the document picker answers in
onActivityResult). Without one it is the platform's NativeActivity: such a tap
only brings the application forward, a deep link reaches it only if it starts
the application, and every dialog answers as if cancelled.

`--agent` builds with the application's `agent` feature, grants INTERNET (no
socket opens on Android without it) and forwards port 7878 from this machine to
the device, so an agent here drives the application there.

The iOS path builds for the simulator and has NOT been run: it was written on
Windows, where nothing Apple can be linked. It is the documented minimum — an
.app directory holding the executable and an Info.plist, installed with
`xcrun simctl` — and a device build additionally needs signing, which it does
not attempt.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ACTIVITY_SOURCE = ROOT / "scripts" / "android" / "DeweyActivity.java"
DEWEY_ACTIVITY = "ai.nervosys.dewey.DeweyActivity"
NATIVE_ACTIVITY = "android.app.NativeActivity"
DEFAULT_CRATE = ROOT / "examples" / "mobile" / "Cargo.toml"
ABIS = {
    "arm64-v8a": "aarch64-linux-android",
    "armeabi-v7a": "armv7-linux-androideabi",
    "x86_64": "x86_64-linux-android",
    "x86": "i686-linux-android",
}
AGENT_PORT = 7878


def fail(message: str) -> "NoReturn":  # noqa: F821
    print(f"error: {message}", file=sys.stderr)
    sys.exit(1)


def run(cmd: list, **kw) -> subprocess.CompletedProcess:
    print("--", " ".join(str(c) for c in cmd), flush=True)
    result = subprocess.run([str(c) for c in cmd], **kw)
    if result.returncode != 0:
        fail(f"{Path(str(cmd[0])).name} exited with {result.returncode}")
    return result


def exe(path: Path) -> Path:
    """The SDK ships `.exe` and `.bat` wrappers on Windows."""
    if os.name == "nt":
        for suffix in (".exe", ".bat", ".cmd"):
            candidate = path.with_name(path.name + suffix)
            if candidate.exists():
                return candidate
    return path


def newest(directory: Path, prefix: str = "") -> Path | None:
    if not directory.is_dir():
        return None

    def key(p: Path):
        parts = p.name[len(prefix):].replace("-", ".").split(".")
        return [int(x) if x.isdigit() else -1 for x in parts]

    found = [p for p in directory.iterdir() if p.is_dir() and p.name.startswith(prefix)]
    return max(found, key=key) if found else None


def platform_level(name: str) -> tuple[int, int, int] | None:
    """(API, minor, plain-over-extension) for a `platforms/` directory name.

    >>> platform_level("android-35"), platform_level("android-37.0")
    ((35, 0, 1), (37, 0, 1))
    >>> platform_level("android-35-ext15"), platform_level("android-Baklava")
    ((35, 0, 0), None)
    """
    m = re.fullmatch(r"android-(\d+)(?:\.(\d+))?(-ext\d+)?", name)
    if not m:
        return None
    return int(m.group(1)), int(m.group(2) or 0), 0 if m.group(3) else 1


# ── Android ──────────────────────────────────────────────────────────────────


class Sdk:
    def __init__(self) -> None:
        self.root = self._find_root()
        self.ndk = self._find_ndk()
        self.build_tools = newest(self.root / "build-tools") if self.root else None
        self.platform = self._find_platform()

    @staticmethod
    def _find_root() -> Path | None:
        for var in ("ANDROID_HOME", "ANDROID_SDK_ROOT"):
            if os.environ.get(var) and Path(os.environ[var]).is_dir():
                return Path(os.environ[var])
        home = Path.home()
        for guess in (
            Path(os.environ.get("LOCALAPPDATA", home)) / "Android" / "Sdk",
            home / "Library" / "Android" / "sdk",
            home / "Android" / "Sdk",
        ):
            if guess.is_dir():
                return guess
        return None

    def _find_ndk(self) -> Path | None:
        for var in ("ANDROID_NDK_HOME", "ANDROID_NDK_ROOT", "NDK_HOME"):
            if os.environ.get(var) and Path(os.environ[var]).is_dir():
                return Path(os.environ[var])
        return newest(self.root / "ndk") if self.root else None

    def _find_platform(self) -> Path | None:
        if not self.root:
            return None
        platforms = self.root / "platforms"
        if not platforms.is_dir():
            return None
        # Names seen: android-35, android-37.0, and android-35-ext15, an
        # extension-SDK variant of API 35 that GitHub's runners install. The
        # last one broke the first version of this, which read everything
        # after the final dash as a number. Anything that does not parse is
        # skipped; at equal API the plain platform wins over an extension.
        candidates = [
            (level, p)
            for p in platforms.iterdir()
            if (p / "android.jar").exists() and (level := platform_level(p.name))
        ]
        if not candidates:
            return None
        return max(candidates, key=lambda c: c[0])[1]

    @property
    def api(self) -> int:
        level = platform_level(self.platform.name) if self.platform else None
        return level[0] if level else 0

    def tool(self, name: str) -> Path:
        if name == "adb":
            return exe(self.root / "platform-tools" / "adb")
        return exe(self.build_tools / name)

    def env(self) -> dict:
        env = dict(os.environ)
        env["ANDROID_HOME"] = str(self.root)
        env["ANDROID_NDK_HOME"] = str(self.ndk)
        return env

    def problems(self) -> list[str]:
        out = []
        if not self.root:
            out.append("no Android SDK: set ANDROID_HOME")
        else:
            if not self.build_tools:
                out.append("no build-tools in the SDK: sdkmanager 'build-tools;35.0.0'")
            if not self.platform:
                out.append("no platform in the SDK: sdkmanager 'platforms;android-35'")
            if not exe(self.root / "platform-tools" / "adb").exists():
                out.append("no platform-tools in the SDK: sdkmanager platform-tools")
        if not self.ndk:
            out.append("no NDK: sdkmanager 'ndk;27.2.12479018', or set ANDROID_NDK_HOME")
        if not shutil.which("cargo-ndk"):
            out.append("no cargo-ndk: cargo install cargo-ndk")
        has_key = os.environ.get("DEWEY_KEYSTORE") or (Path.home() / ".android" / "debug.keystore").exists()
        if not has_key and not shutil.which("keytool"):
            out.append("no debug signing key, and no keytool (a JDK) to make one")
        if not shutil.which("java"):
            out.append("no java on PATH: apksigner needs a JDK or JRE")
        return out


def crate_info(manifest: Path) -> dict:
    meta = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--no-deps", "--format-version", "1", "--manifest-path", str(manifest)],
            check=True,
            capture_output=True,
            text=True,
        ).stdout
    )
    package = next(p for p in meta["packages"] if Path(p["manifest_path"]).resolve() == manifest.resolve())
    lib = next((t for t in package["targets"] if "cdylib" in t["crate_types"]), None)
    if lib is None:
        fail(f"{package['name']} has no cdylib: add crate-type = [\"cdylib\", \"rlib\"] to [lib]")
    bins = [t["name"] for t in package["targets"] if "bin" in t["kind"]]
    mobile = (package.get("metadata") or {}).get("dewey", {}).get("mobile", {})
    return {
        "name": package["name"],
        "lib": lib["name"].replace("-", "_"),
        "bin": bins[0] if bins else None,
        "app_id": mobile.get("app_id", "ai.nervosys.dewey." + package["name"].replace("-", "_")),
        "label": mobile.get("label", package["name"]),
        # Short names (`POST_NOTIFICATIONS`) mean android.permission.*; a
        # dotted name is taken as written. A runtime permission still has to
        # be granted by the user: the manifest only makes asking possible.
        "uses_permissions": [
            p if "." in p else "android.permission." + p
            for p in mobile.get("permissions", [])
        ],
        # URL schemes Android sends to the application as deep links. The
        # application lists the same ones in `Program::on_deep_link`.
        "deep_links": [deep_link_scheme(s) for s in mobile.get("deep_links", [])],
        "min_sdk": int(mobile.get("min_sdk", 26)),
        # Pinned rather than "the newest platform installed": a preview SDK
        # changes behaviour (predictive back did), and the target is a promise
        # about which behaviour the application was written against.
        "target_sdk": int(mobile.get("target_sdk", 36)),
        "version": package["version"],
        "target_dir": Path(meta["target_directory"]),
    }


def deep_link_scheme(scheme: str) -> str:
    # Android compares schemes case-sensitively and expects lower case.
    if not re.fullmatch(r"[a-z][a-z0-9+.-]*", scheme):
        fail(f"deep_links: {scheme!r} is not a lower-case URL scheme (notes, x-notes, notes+v1)")
    if scheme in ("http", "https", "dewey-notification"):
        fail(f"deep_links: {scheme!r} is not the application's own scheme")
    return scheme


DEEP_LINK_FILTER = """            <intent-filter>
                <action android:name="android.intent.action.VIEW" />
                <category android:name="android.intent.category.DEFAULT" />
                <category android:name="android.intent.category.BROWSABLE" />
                <data android:scheme="{scheme}" />
            </intent-filter>
"""


MANIFEST = """<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="{app_id}"
    android:versionCode="1"
    android:versionName="{version}">
{permissions}
    <!-- enableOnBackInvokedCallback="false": from API 36 Android handles
         Back itself through predictive back, finishes the activity, and never
         delivers KEYCODE_BACK - so a Dewey application's handle_mobile(Back)
         was not called at all. A native activity has no Java to register an
         OnBackInvokedCallback with; opting out is what gives Back to the
         application. Android 16 honours the opt-out and calls it temporary. -->
    <application
        android:label="{label}"
        android:hasCode="{has_code}"
        android:enableOnBackInvokedCallback="false"
        android:extractNativeLibs="true">
        <!-- NativeActivity, the platform's own activity that loads a native
             library and calls its android_main, or DeweyActivity, which is
             NativeActivity plus onNewIntent. No Gradle.
             configChanges keeps rotation and a keyboard appearing from
             destroying the activity, which would restart the application.
             singleTask: a link from another application, or a tap on a
             notification, goes to the one running activity (onNewIntent)
             rather than starting a second, which android-activity cannot
             host in the same process. -->
        <activity
            android:name="{activity}"
            android:exported="true"
            android:launchMode="singleTask"
            android:theme="@android:style/Theme.DeviceDefault.NoActionBar"
            android:windowSoftInputMode="adjustResize"
            android:configChanges="orientation|screenSize|screenLayout|smallestScreenSize|keyboard|keyboardHidden|navigation|uiMode|density">
            <meta-data android:name="android.app.lib_name" android:value="{lib}" />
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
{deep_link_filters}        </activity>
    </application>
</manifest>
"""


def javac() -> Path | None:
    home = os.environ.get("JAVA_HOME")
    if home and exe(Path(home) / "bin" / "javac").exists():
        return exe(Path(home) / "bin" / "javac")
    found = shutil.which("javac")
    return Path(found) if found else None


def build_activity(sdk: "Sdk", out: Path, min_sdk: int) -> Path | None:
    """Compile DeweyActivity to a classes.dex, or None without a JDK."""
    compiler = javac()
    if not compiler:
        print("note: no JDK (javac), so the activity is NativeActivity: a tap on a "
              "notification or a deep link will not reach a running application, and "
              "dialogs will answer as if cancelled")
        return None
    classes = out / "classes"
    classes.mkdir()
    android_jar = sdk.platform / "android.jar"
    # Java 8 bytecode: what every d8 reads. -Xlint:-options quiets newer JDKs'
    # note that 8 is old.
    run([compiler, "--release", "8", "-Xlint:-options", "-classpath", android_jar,
         "-d", classes, ACTIVITY_SOURCE])
    run([sdk.tool("d8"), "--release", "--min-api", str(min_sdk), "--lib", android_jar,
         "--output", out, *sorted(classes.rglob("*.class"))])
    dex = out / "classes.dex"
    if not dex.exists():
        fail(f"d8 did not produce {dex}")
    return dex


def debug_keystore() -> Path:
    store = Path.home() / ".android" / "debug.keystore"
    if not store.exists():
        store.parent.mkdir(parents=True, exist_ok=True)
        run([
            "keytool", "-genkeypair", "-v", "-keystore", store, "-alias", "androiddebugkey",
            "-keyalg", "RSA", "-keysize", "2048", "-validity", "10000",
            "-storepass", "android", "-keypass", "android",
            "-dname", "CN=Android Debug,O=Android,C=US",
        ])
    return store


def android_build(args) -> tuple[Path, dict, Sdk]:
    sdk = Sdk()
    problems = sdk.problems()
    if problems:
        fail("the Android toolchain is incomplete:\n  " + "\n  ".join(problems))
    manifest = Path(args.manifest_path).resolve()
    info = crate_info(manifest)
    profile = "release" if args.release else "debug"
    out = info["target_dir"] / "dewey-mobile" / info["name"] / profile
    shutil.rmtree(out, ignore_errors=True)
    (out / "lib").mkdir(parents=True)

    abis = args.abi or ["arm64-v8a", "x86_64"]
    for abi in abis:
        if abi not in ABIS:
            fail(f"unknown ABI {abi}: one of {', '.join(ABIS)}")
    features = list(args.features or [])
    if args.agent:
        features.append("agent")
    cmd = ["cargo", "ndk", "--platform", str(info["min_sdk"]), "-o", out / "lib"]
    for abi in abis:
        cmd += ["-t", abi]
    cmd += ["build", "--lib", "--manifest-path", manifest]
    if args.release:
        cmd.append("--release")
    if features:
        cmd += ["--features", ",".join(features)]
    run(cmd, env=sdk.env())

    for abi in abis:
        so = out / "lib" / abi / f"lib{info['lib']}.so"
        if not so.exists():
            fail(f"cargo-ndk did not produce {so}")

    wanted = list(info["uses_permissions"])
    if args.agent and "android.permission.INTERNET" not in wanted:
        wanted.append("android.permission.INTERNET")
    permissions = "".join(
        f'    <uses-permission android:name="{p}" />\n' for p in wanted
    )
    dex = build_activity(sdk, out, info["min_sdk"])
    info["activity"] = DEWEY_ACTIVITY if dex else NATIVE_ACTIVITY
    (out / "AndroidManifest.xml").write_text(
        MANIFEST.format(
            permissions=permissions,
            has_code="true" if dex else "false",
            deep_link_filters="".join(DEEP_LINK_FILTER.format(scheme=s) for s in info["deep_links"]),
            **info,
        ),
        encoding="utf-8",
    )

    unaligned = out / "unaligned.apk"
    link = [
        sdk.tool("aapt2"), "link", "-o", unaligned,
        "--manifest", out / "AndroidManifest.xml",
        "-I", sdk.platform / "android.jar",
        "--min-sdk-version", str(info["min_sdk"]),
        "--target-sdk-version", str(min(info["target_sdk"], sdk.api)),
    ]
    if not args.release:
        link.append("--debug-mode")
    run(link)

    # The libraries go in uncompressed, so zipalign can page-align them and the
    # loader can map them straight out of the APK.
    with zipfile.ZipFile(unaligned, "a") as apk:
        if dex:
            apk.write(dex, "classes.dex", compress_type=zipfile.ZIP_DEFLATED)
        for so in sorted((out / "lib").rglob("*.so")):
            apk.write(so, so.relative_to(out).as_posix(), compress_type=zipfile.ZIP_STORED)

    aligned = out / "aligned.apk"
    run([sdk.tool("zipalign"), "-f", "-p", "4", unaligned, aligned])
    apk = out / f"{info['name']}-{profile}.apk"
    if args.release and not os.environ.get("DEWEY_KEYSTORE"):
        print("note: signing a release build with the debug key; set DEWEY_KEYSTORE, "
              "DEWEY_KEYSTORE_PASS and DEWEY_KEY_ALIAS to sign it for distribution")
    store = Path(os.environ.get("DEWEY_KEYSTORE") or debug_keystore())
    password = os.environ.get("DEWEY_KEYSTORE_PASS", "android")
    alias = os.environ.get("DEWEY_KEY_ALIAS", "androiddebugkey")
    run([
        sdk.tool("apksigner"), "sign", "--ks", store, "--ks-pass", f"pass:{password}",
        "--key-pass", f"pass:{password}", "--ks-key-alias", alias, "--out", apk, aligned,
    ])
    print(f"built {apk}")
    return apk, info, sdk


def android_run(args) -> None:
    apk, info, sdk = android_build(args)
    adb = [sdk.tool("adb")] + (["-s", args.device] if args.device else [])
    run(adb + ["install", "-r", apk])
    run(adb + ["shell", "am", "force-stop", info["app_id"]])
    if args.agent:
        run(adb + ["forward", f"tcp:{AGENT_PORT}", f"tcp:{AGENT_PORT}"])
    run(adb + ["shell", "am", "start", "-n", f"{info['app_id']}/{info['activity']}"])
    if args.agent:
        print(f"agent protocol: 127.0.0.1:{AGENT_PORT} on this machine reaches the application")
    if args.logcat:
        pid = ""
        for _ in range(20):
            got = subprocess.run(adb + ["shell", "pidof", info["app_id"]], capture_output=True, text=True)
            pid = got.stdout.strip()
            if pid:
                break
            import time
            time.sleep(0.25)
        cmd = adb + ["logcat", "-v", "brief"] + ([f"--pid={pid}"] if pid else [])
        print("--", " ".join(str(c) for c in cmd), flush=True)
        try:
            subprocess.run([str(c) for c in cmd])
        except KeyboardInterrupt:
            pass


# ── iOS (unverified: see the module docstring) ───────────────────────────────

INFO_PLIST = """<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>{app_id}</string>
    <key>CFBundleExecutable</key><string>{bin}</string>
    <key>CFBundleName</key><string>{label}</string>
    <key>CFBundleDisplayName</key><string>{label}</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>CFBundleShortVersionString</key><string>{version}</string>
    <key>MinimumOSVersion</key><string>14.0</string>
    <key>UIRequiresFullScreen</key><true/>
    <!-- Without a launch screen iOS runs the application letterboxed at an
         old phone's resolution. An empty dictionary is enough. -->
    <key>UILaunchScreen</key><dict/>
</dict>
</plist>
"""


def ios_run(args) -> None:
    if platform.system() != "Darwin":
        fail("iOS builds need macOS and Xcode")
    manifest = Path(args.manifest_path).resolve()
    info = crate_info(manifest)
    if not info["bin"]:
        fail(f"{info['name']} has no binary target; iOS runs `fn main`")
    target = "aarch64-apple-ios-sim" if platform.machine() == "arm64" else "x86_64-apple-ios"
    profile = "release" if args.release else "debug"
    cmd = ["cargo", "build", "--bin", info["bin"], "--target", target, "--manifest-path", manifest]
    if args.release:
        cmd.append("--release")
    run(cmd)
    app = info["target_dir"] / "dewey-mobile" / info["name"] / f"{info['bin']}.app"
    shutil.rmtree(app, ignore_errors=True)
    app.mkdir(parents=True)
    shutil.copy2(info["target_dir"] / target / profile / info["bin"], app / info["bin"])
    (app / "Info.plist").write_text(INFO_PLIST.format(**info), encoding="utf-8")
    # Booting a simulator that is already booted fails, harmlessly.
    subprocess.run(["xcrun", "simctl", "boot", args.device or "iPhone 15"])
    run(["xcrun", "simctl", "install", "booted", app])
    run(["xcrun", "simctl", "launch", "--console-pty", "booted", info["app_id"]])


# ── doctor ───────────────────────────────────────────────────────────────────


def doctor(_args) -> None:
    sdk = Sdk()
    print(f"Android SDK      {sdk.root or 'missing'}")
    print(f"Android NDK      {sdk.ndk or 'missing'}")
    print(f"build-tools      {sdk.build_tools.name if sdk.build_tools else 'missing'}")
    print(f"platform         {sdk.platform.name if sdk.platform else 'missing'}")
    print(f"cargo-ndk        {shutil.which('cargo-ndk') or 'missing'}")
    print(f"javac (optional) {javac() or 'missing: notification taps reach only a starting application'}")
    installed = subprocess.run(["rustup", "target", "list", "--installed"], capture_output=True, text=True).stdout.split()
    for abi, triple in ABIS.items():
        print(f"{abi:<16} {'ok' if triple in installed else 'rustup target add ' + triple}")
    print(f"macOS (for iOS)  {'yes' if platform.system() == 'Darwin' else 'no: iOS cannot be built here'}")
    problems = sdk.problems()
    if problems:
        print("\nTo fix:\n  " + "\n  ".join(problems))
        sys.exit(1)
    print("\nReady to build for Android.")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = parser.add_subparsers(dest="platform", required=True)
    sub.add_parser("doctor", help="say what the toolchain is missing").set_defaults(func=doctor)

    def common(p):
        p.add_argument("--manifest-path", default=str(DEFAULT_CRATE))
        p.add_argument("--release", action="store_true")
        p.add_argument("--features", action="append", help="cargo features for the application")
        p.add_argument("--device", help="adb serial or simulator name")

    android = sub.add_parser("android").add_subparsers(dest="action", required=True)
    for name, func in (("build", android_build), ("run", android_run)):
        p = android.add_parser(name)
        common(p)
        p.add_argument("--abi", action="append", help=f"one of {', '.join(ABIS)}; repeatable")
        p.add_argument("--agent", action="store_true",
                       help=f"serve the agent protocol and forward port {AGENT_PORT}")
        p.add_argument("--logcat", action="store_true", help="stream the application's log")
        p.set_defaults(func=func)

    ios = sub.add_parser("ios").add_subparsers(dest="action", required=True)
    p = ios.add_parser("run", help="build for the simulator and launch it (unverified)")
    common(p)
    p.set_defaults(func=ios_run)

    args = parser.parse_args()
    args.func(args)


if __name__ == "__main__":
    main()
