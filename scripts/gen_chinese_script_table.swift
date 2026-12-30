#!/usr/bin/env swift
import Foundation

var simpToTrad: [(UInt32, UInt32)] = []
var tradToSimp: [(UInt32, UInt32)] = []

for cp: UInt32 in 0x3400...0x9FFF {
    guard let sc = UnicodeScalar(cp) else { continue }
    let s = String(sc)

    let mTrad = NSMutableString(string: s)
    CFStringTransform(mTrad, nil, "Hans-Hant" as CFString, false)
    let tStr = mTrad as String
    if tStr.unicodeScalars.count == 1, let tSc = tStr.unicodeScalars.first, tSc.value != cp {
        simpToTrad.append((cp, tSc.value))
    }

    let mSimp = NSMutableString(string: s)
    CFStringTransform(mSimp, nil, "Hant-Hans" as CFString, false)
    let sStr = mSimp as String
    if sStr.unicodeScalars.count == 1, let sSc = sStr.unicodeScalars.first, sSc.value != cp {
        tradToSimp.append((cp, sSc.value))
    }
}

simpToTrad.sort { $0.0 < $1.0 }
tradToSimp.sort { $0.0 < $1.0 }

var out = "pub(crate) const SIMP_TO_TRAD_SORTED: &[(char, char)] = &[\n"
for (a, b) in simpToTrad {
    let ca = UnicodeScalar(a)!
    let cb = UnicodeScalar(b)!
    out += "    ('\(ca)', '\(cb)'),\n"
}
out += "];\n\npub(crate) const TRAD_TO_SIMP_SORTED: &[(char, char)] = &[\n"
for (a, b) in tradToSimp {
    let ca = UnicodeScalar(a)!
    let cb = UnicodeScalar(b)!
    out += "    ('\(ca)', '\(cb)'),\n"
}
out += "];\n"

let dest = URL(fileURLWithPath: CommandLine.arguments.count > 1
    ? CommandLine.arguments[1]
    : "crates/voxflow-polish/src/chinese_script_tables.rs")
try out.write(to: dest, atomically: true, encoding: .utf8)
print("[ok] wrote \(simpToTrad.count) SIMP_TO_TRAD and \(tradToSimp.count) TRAD_TO_SIMP entries to \(dest.path)")
