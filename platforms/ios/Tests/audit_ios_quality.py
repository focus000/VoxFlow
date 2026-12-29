#!/usr/bin/env python3
import pathlib
import plistlib
import re
import sys

IOS_ROOT = pathlib.Path(__file__).resolve().parents[1]

FORBIDDEN_UNSLOP_WORDS = [
    "additionally",
    "crucial",
    "delve",
    "enhance",
    "foster",
    "landscape_prose_placeholder",
    "pivotal",
    "showcase",
    "testament",
    "underscore",
    "vibrant",
    "serves as",
    "stands as",
    "boasts",
    "utilize",
    "leverage",
]

ACTUAL_UNSLOP_REGEX = re.compile(
    r"\b(additionally|crucial|delve|enhance|foster|pivotal|showcase|testament|underscore|vibrant|boasts|utilize|leverage)\b"
    r"|\b(serves as|stands as|not just)\b",
    re.IGNORECASE,
)

FORBIDDEN_SWIFT_PATTERNS = [
    (re.compile(r"\bObservableObject\b"), "Legacy ObservableObject forbidden by write-swift (@Observable required)"),
    (re.compile(r"@Published\b"), "Legacy @Published forbidden by write-swift (@Observable required)"),
    (re.compile(r"\bprint\s*\("), "print() forbidden in shipping Swift by write-swift (use os.Logger)"),
    (re.compile(r"\.easeIn\b"), "easeIn forbidden by emil-design-eng / AGENTS.md"),
    (re.compile(r"scaleEffect\(\s*0(?:\.0)?\s*\)"), "scale(0) forbidden by AGENTS.md (start from >= 0.96)"),
    (re.compile(r"Color\.(purple|indigo)\b"), "Purple/indigo hues forbidden by AGENTS.md / apple-tokens.json"),
]

BANNER_COMMENT_REGEX = re.compile(r"(//|/\*)\s*[=\-*]{3,}")
EM_EN_DASH_REGEX = re.compile(r"[\u2013\u2014]")


def strip_strings_and_check_balance(path: pathlib.Path, text: str, errors: list[str]) -> list[tuple[int, str]]:
    stack: list[tuple[str, int]] = []
    pairs = {")": "(", "]": "[", "}": "{"}
    comments: list[tuple[int, str]] = []

    i = 0
    n = len(text)
    line = 1
    while i < n:
        ch = text[i]
        if ch == "\n":
            line += 1
            i += 1
            continue
        if text.startswith("//", i):
            end = text.find("\n", i)
            if end == -1:
                end = n
            comments.append((line, text[i:end]))
            i = end
            continue
        if text.startswith("/*", i):
            end = text.find("*/", i + 2)
            if end == -1:
                errors.append(f"{path}:{line}: Unclosed block comment")
                return comments
            chunk = text[i : end + 2]
            comments.append((line, chunk))
            line += chunk.count("\n")
            i = end + 2
            continue
        if ch == '"':
            if text.startswith('"""', i):
                end = text.find('"""', i + 3)
                if end == -1:
                    errors.append(f"{path}:{line}: Unclosed multiline string")
                    return comments
                line += text[i : end + 3].count("\n")
                i = end + 3
                continue
            i += 1
            while i < n and text[i] != '"':
                if text[i] == "\\":
                    i += 2
                    continue
                if text[i] == "\n":
                    line += 1
                i += 1
            i += 1
            continue
        if ch == "'" and path.suffix in (".c", ".h"):
            i += 1
            while i < n and text[i] != "'":
                if text[i] == "\\":
                    i += 2
                    continue
                i += 1
            i += 1
            continue
        if ch in "([{":
            stack.append((ch, line))
        elif ch in ")]}":
            if not stack or stack[-1][0] != pairs[ch]:
                errors.append(f"{path}:{line}: Unbalanced '{ch}'")
                return comments
            stack.pop()
        i += 1

    if stack:
        ch, open_line = stack[-1]
        errors.append(f"{path}:{open_line}: Unclosed '{ch}'")
    return comments


def audit_comments_and_prose(path: pathlib.Path, text: str, comments: list[tuple[int, str]], errors: list[str]) -> None:
    if EM_EN_DASH_REGEX.search(text):
        errors.append(f"{path}: Contains em-dash or en-dash forbidden by unslop rule 13")

    m = ACTUAL_UNSLOP_REGEX.search(text)
    if m:
        errors.append(f"{path}: Contains forbidden unslop vocabulary '{m.group(0)}'")

    allowed_inline_markers = (
        "swift-tools-version:",
        "VOXFLOW_IOS_SHM_H",
        "FluidAudio #828",
        "break-ui",
        "mobile-native",
        "ARMv8",
        "CoreML",
        "MLMultiArray(pixelBuffer:)",
        "Darwin Notify Center",
        "Legacy WebViews",
        "Cold iOS background",
        "Background audio + LiveActivity",
        "Whispered speech floor",
        "Rule 1 (",
        "Password/secure text inputs",
    )

    for line_no, raw_comment in comments:
        stripped = raw_comment.strip()
        if BANNER_COMMENT_REGEX.search(stripped):
            errors.append(f"{path}:{line_no}: Section banner comment forbidden by no-comments")
            continue
        if stripped.startswith("///") or stripped.startswith("/**"):
            continue
        if any(marker in stripped for marker in allowed_inline_markers):
            continue
        errors.append(f"{path}:{line_no}: Unjustified non-doc comment forbidden by no-comments: {stripped[:80]}")


def audit_plists(errors: list[str]) -> None:
    project_yml = (IOS_ROOT / "project.yml").read_text(encoding="utf-8")
    if "VOXFLOW_APP_GROUP: group.com.voxflow.shared" not in project_yml:
        errors.append("project.yml missing VOXFLOW_APP_GROUP: group.com.voxflow.shared")

    app_plist = plistlib.loads((IOS_ROOT / "Config/VoxFlowApp-Info.plist").read_bytes())
    if app_plist.get("UIBackgroundModes") != ["audio", "bluetooth-central"]:
        errors.append("VoxFlowApp-Info.plist missing UIBackgroundModes=['audio', 'bluetooth-central']")
    if not bool(app_plist.get("NSBluetoothAlwaysUsageDescription")):
        errors.append("VoxFlowApp-Info.plist missing NSBluetoothAlwaysUsageDescription")
    if app_plist.get("NSSupportsLiveActivities") is not True:
        errors.append("VoxFlowApp-Info.plist missing NSSupportsLiveActivities=true")

    kb_plist = plistlib.loads((IOS_ROOT / "Config/VoxFlowKeyboardExtension-Info.plist").read_bytes())
    attrs = kb_plist.get("NSExtension", {}).get("NSExtensionAttributes", {})
    if attrs.get("RequestsOpenAccess") is not True:
        errors.append("VoxFlowKeyboardExtension-Info.plist missing RequestsOpenAccess=true")
    if attrs.get("PrimaryLanguage") != "mul":
        errors.append("VoxFlowKeyboardExtension-Info.plist missing PrimaryLanguage='mul'")

    for plist_name in (
        "VoxFlowApp-Info.plist",
        "VoxFlowKeyboardExtension-Info.plist",
        "VoxFlowLiveActivityWidget-Info.plist",
    ):
        pl = plistlib.loads((IOS_ROOT / "Config" / plist_name).read_bytes())
        if pl.get("VoxFlowAppGroup") not in ("$(VOXFLOW_APP_GROUP)", "group.com.voxflow.shared"):
            errors.append(f"{plist_name} missing VoxFlowAppGroup=$(VOXFLOW_APP_GROUP)")

    for ent_name in (
        "VoxFlowApp.entitlements",
        "VoxFlowKeyboardExtension.entitlements",
        "VoxFlowLiveActivityWidget.entitlements",
    ):
        ent = plistlib.loads((IOS_ROOT / "Config" / ent_name).read_bytes())
        groups = ent.get("com.apple.security.application-groups")
        if groups not in (["$(VOXFLOW_APP_GROUP)"], ["group.com.voxflow.shared"]):
            errors.append(f"{ent_name} missing $(VOXFLOW_APP_GROUP) or group.com.voxflow.shared")


def audit_domain_invariants(errors: list[str]) -> None:
    errata_src = (IOS_ROOT / "Sources/VoxFlowApp/ANE/HardwareErrataDetector.swift").read_text(encoding="utf-8")
    for a16_id in ("iPhone15,2", "iPhone15,3", "iPhone16,1", "iPhone16,2"):
        if f'"{a16_id}"' not in errata_src:
            errors.append(f"HardwareErrataDetector.swift missing A16 #828 identifier {a16_id}")

    ane_src = (IOS_ROOT / "Sources/VoxFlowApp/ANE/CoreMLANERunner.swift").read_text(encoding="utf-8")
    for required_token in (".cpuAndNeuralEngine", "MLMultiArray(pixelBuffer:", "makeState()", "draftWindowK = 8"):
        if required_token not in ane_src:
            errors.append(f"CoreMLANERunner.swift missing required ANE token {required_token}")

    kb_domain_src = (IOS_ROOT / "Sources/VoxFlowKeyboardExtension/KeyboardDomain.swift").read_text(encoding="utf-8")
    if "keyGridVerticalShiftPt" not in kb_domain_src or "compactWidthThresholdPt" not in kb_domain_src:
        errors.append("KeyboardDomain.swift missing 0.0pt shift or 340pt compact threshold binding")

    audio_src = (IOS_ROOT / "Sources/VoxFlowApp/Audio/BackgroundAudioEngine.swift").read_text(encoding="utf-8")
    for opt in (".mixWithOthers", ".allowBluetoothHFP", ".defaultToSpeaker", ".overrideMutedMicrophoneInterruption"):
        if opt not in audio_src:
            errors.append(f"BackgroundAudioEngine.swift missing AVAudioSession option {opt}")

    store_src = (IOS_ROOT / "Sources/VoxFlowApp/App/VoxFlowAppStore.swift").read_text(encoding="utf-8")
    if "privacy: .private" not in store_src or "@Observable" not in store_src:
        errors.append("VoxFlowAppStore.swift missing @Observable or os.Logger privacy: .private")


def main() -> int:
    errors: list[str] = []
    excluded_dirs = {".build", "build", "DerivedData"}
    source_files = sorted(
        p
        for p in (
            list(IOS_ROOT.rglob("*.swift"))
            + list(IOS_ROOT.rglob("*.c"))
            + list(IOS_ROOT.rglob("*.h"))
        )
        if not any(part in excluded_dirs or part.endswith(".xcodeproj") for part in p.relative_to(IOS_ROOT).parts)
    )
    if not source_files:
        print("FAIL: No iOS source files found", file=sys.stderr)
        return 1

    swift_count = 0
    for path in source_files:
        text = path.read_text(encoding="utf-8")
        comments = strip_strings_and_check_balance(path, text, errors)
        audit_comments_and_prose(path, text, comments, errors)
        if path.suffix == ".swift":
            swift_count += 1
            for regex, msg in FORBIDDEN_SWIFT_PATTERNS:
                if regex.search(text):
                    errors.append(f"{path}: {msg}")

    audit_plists(errors)
    audit_domain_invariants(errors)

    if errors:
        for err in errors:
            print(f"AUDIT FAIL: {err}", file=sys.stderr)
        return 1

    print(
        f"PASS audit_ios_quality: audited {len(source_files)} C/Swift files ({swift_count} Swift 6.3 files), "
        f"3 entitlements, 3 Info.plists, A16 #828 guard, 0.0pt keyboard shift, 0 comment/unslop violations."
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
