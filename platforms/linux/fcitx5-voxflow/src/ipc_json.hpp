#ifndef FCITX5_VOXFLOW_IPC_JSON_HPP
#define FCITX5_VOXFLOW_IPC_JSON_HPP

#include <cctype>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <optional>
#include <string>
#include <string_view>

namespace voxflow::json {

inline std::string escape(std::string_view input) {
    std::string out;
    out.reserve(input.size() + 8);
    for (unsigned char ch : input) {
        switch (ch) {
            case '"':
                out += "\\\"";
                break;
            case '\\':
                out += "\\\\";
                break;
            case '\b':
                out += "\\b";
                break;
            case '\f':
                out += "\\f";
                break;
            case '\n':
                out += "\\n";
                break;
            case '\r':
                out += "\\r";
                break;
            case '\t':
                out += "\\t";
                break;
            default:
                if (ch < 0x20) {
                    char buf[8];
                    std::snprintf(buf, sizeof(buf), "\\u%04x", static_cast<unsigned int>(ch));
                    out += buf;
                } else {
                    out.push_back(static_cast<char>(ch));
                }
                break;
        }
    }
    return out;
}

inline size_t find_field_value_offset(std::string_view obj, std::string_view key) {
    std::string pattern = "\"";
    pattern.append(key);
    pattern.push_back('"');

    size_t search_pos = 0;
    while (search_pos < obj.size()) {
        size_t pos = obj.find(pattern, search_pos);
        if (pos == std::string_view::npos) {
            return std::string_view::npos;
        }
        size_t after = pos + pattern.size();
        while (after < obj.size() && (obj[after] == ' ' || obj[after] == '\t')) {
            ++after;
        }
        if (after < obj.size() && obj[after] == ':') {
            ++after;
            while (after < obj.size() && (obj[after] == ' ' || obj[after] == '\t')) {
                ++after;
            }
            return after;
        }
        search_pos = pos + pattern.size();
    }
    return std::string_view::npos;
}

inline void append_utf8_codepoint(std::string &out, uint32_t cp) {
    if (cp <= 0x7Fu) {
        out.push_back(static_cast<char>(cp));
    } else if (cp <= 0x7FFu) {
        out.push_back(static_cast<char>(0xC0u | (cp >> 6)));
        out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
    } else if (cp <= 0xFFFFu) {
        out.push_back(static_cast<char>(0xE0u | (cp >> 12)));
        out.push_back(static_cast<char>(0x80u | ((cp >> 6) & 0x3Fu)));
        out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
    } else if (cp <= 0x10FFFFu) {
        out.push_back(static_cast<char>(0xF0u | (cp >> 18)));
        out.push_back(static_cast<char>(0x80u | ((cp >> 12) & 0x3Fu)));
        out.push_back(static_cast<char>(0x80u | ((cp >> 6) & 0x3Fu)));
        out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
    }
}

inline std::optional<uint32_t> parse_hex4(std::string_view hex) {
    if (hex.size() < 4) {
        return std::nullopt;
    }
    uint32_t val = 0;
    for (size_t i = 0; i < 4; ++i) {
        char c = hex[i];
        val <<= 4;
        if (c >= '0' && c <= '9') {
            val |= static_cast<uint32_t>(c - '0');
        } else if (c >= 'a' && c <= 'f') {
            val |= static_cast<uint32_t>(10 + (c - 'a'));
        } else if (c >= 'A' && c <= 'F') {
            val |= static_cast<uint32_t>(10 + (c - 'A'));
        } else {
            return std::nullopt;
        }
    }
    return val;
}

inline std::optional<std::string> extract_string(std::string_view obj, std::string_view key) {
    size_t idx = find_field_value_offset(obj, key);
    if (idx == std::string_view::npos || idx >= obj.size() || obj[idx] != '"') {
        return std::nullopt;
    }
    ++idx;
    std::string out;
    while (idx < obj.size()) {
        char c = obj[idx++];
        if (c == '"') {
            return out;
        }
        if (c == '\\') {
            if (idx >= obj.size()) {
                return std::nullopt;
            }
            char esc = obj[idx++];
            switch (esc) {
                case '"':
                    out.push_back('"');
                    break;
                case '\\':
                    out.push_back('\\');
                    break;
                case '/':
                    out.push_back('/');
                    break;
                case 'b':
                    out.push_back('\b');
                    break;
                case 'f':
                    out.push_back('\f');
                    break;
                case 'n':
                    out.push_back('\n');
                    break;
                case 'r':
                    out.push_back('\r');
                    break;
                case 't':
                    out.push_back('\t');
                    break;
                case 'u': {
                    auto hi = parse_hex4(obj.substr(idx));
                    if (!hi) {
                        return std::nullopt;
                    }
                    idx += 4;
                    uint32_t cp = *hi;
                    if (cp >= 0xD800u && cp <= 0xDBFFu && idx + 6 <= obj.size() &&
                        obj[idx] == '\\' && obj[idx + 1] == 'u') {
                        auto lo = parse_hex4(obj.substr(idx + 2));
                        if (lo && *lo >= 0xDC00u && *lo <= 0xDFFFu) {
                            idx += 6;
                            cp = 0x10000u + (((cp - 0xD800u) << 10) | (*lo - 0xDC00u));
                        }
                    }
                    append_utf8_codepoint(out, cp);
                    break;
                }
                default:
                    out.push_back(esc);
                    break;
            }
        } else {
            out.push_back(c);
        }
    }
    return std::nullopt;
}

inline std::optional<uint64_t> extract_u64(std::string_view obj, std::string_view key) {
    size_t idx = find_field_value_offset(obj, key);
    if (idx == std::string_view::npos || idx >= obj.size() || !std::isdigit(static_cast<unsigned char>(obj[idx]))) {
        return std::nullopt;
    }
    uint64_t value = 0;
    while (idx < obj.size() && std::isdigit(static_cast<unsigned char>(obj[idx]))) {
        value = value * 10u + static_cast<uint64_t>(obj[idx] - '0');
        ++idx;
    }
    return value;
}

inline std::optional<bool> extract_bool(std::string_view obj, std::string_view key) {
    size_t idx = find_field_value_offset(obj, key);
    if (idx == std::string_view::npos) {
        return std::nullopt;
    }
    if (obj.substr(idx).starts_with("true")) {
        return true;
    }
    if (obj.substr(idx).starts_with("false")) {
        return false;
    }
    return std::nullopt;
}

inline size_t utf8_char_to_byte_offset(std::string_view utf8, unsigned int char_offset) {
    size_t byte_idx = 0;
    unsigned int chars = 0;
    while (byte_idx < utf8.size() && chars < char_offset) {
        unsigned char lead = static_cast<unsigned char>(utf8[byte_idx]);
        size_t step = 1;
        if ((lead & 0x80u) == 0) {
            step = 1;
        } else if ((lead & 0xE0u) == 0xC0u) {
            step = 2;
        } else if ((lead & 0xF0u) == 0xE0u) {
            step = 3;
        } else if ((lead & 0xF8u) == 0xF0u) {
            step = 4;
        }
        byte_idx = (byte_idx + step <= utf8.size()) ? (byte_idx + step) : utf8.size();
        ++chars;
    }
    return byte_idx;
}

}

#endif
