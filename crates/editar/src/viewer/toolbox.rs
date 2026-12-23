use std::{
    fmt::Write as _,
    io::Read,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use gpui::{ClipboardItem, FocusHandle, Focusable, Subscription, Task, rgb};
use md5::Md5;
use serde_json::Value;
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};
use ui::{ListItem, prelude::*};
use uuid::Uuid;

use crate::{
    editor::color_picker::{ColorPicker, channels, from_hex, to_hex},
    git,
    workspace::act,
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tool {
    Base64Encode,
    Base64Decode,
    UrlEncode,
    UrlDecode,
    HtmlEscape,
    HtmlUnescape,
    Jwt,
    JsonFormat,
    JsonMinify,
    Hash,
    BcryptHash,
    BcryptCheck,
    Uuid,
    Password,
    Time,
    Color,
    Case,
    Numbers,
    Lines,
    Stats,
    Regex,
}

pub const KEYS: [(&str, Tool); 21] = [
    ("base64_encode", Tool::Base64Encode),
    ("base64_decode", Tool::Base64Decode),
    ("url_encode", Tool::UrlEncode),
    ("url_decode", Tool::UrlDecode),
    ("html_escape", Tool::HtmlEscape),
    ("html_unescape", Tool::HtmlUnescape),
    ("jwt_decode", Tool::Jwt),
    ("json_format", Tool::JsonFormat),
    ("json_minify", Tool::JsonMinify),
    ("hashes", Tool::Hash),
    ("bcrypt_hash", Tool::BcryptHash),
    ("bcrypt_check", Tool::BcryptCheck),
    ("uuid", Tool::Uuid),
    ("password", Tool::Password),
    ("time", Tool::Time),
    ("color", Tool::Color),
    ("change_case", Tool::Case),
    ("number_bases", Tool::Numbers),
    ("sort_lines", Tool::Lines),
    ("count", Tool::Stats),
    ("regex", Tool::Regex),
];

pub const TOOLS: [(Tool, &str, IconName, &str); 21] = [
    (
        Tool::Base64Encode,
        "Base64 encode",
        IconName::Lock,
        "Text to encode",
    ),
    (
        Tool::Base64Decode,
        "Base64 decode",
        IconName::Key,
        "Base64 text, standard or URL safe",
    ),
    (
        Tool::UrlEncode,
        "URL encode",
        IconName::Link,
        "Text to encode",
    ),
    (
        Tool::UrlDecode,
        "URL decode",
        IconName::Link,
        "Encoded text",
    ),
    (
        Tool::HtmlEscape,
        "HTML escape",
        IconName::Code,
        "Text to escape",
    ),
    (
        Tool::HtmlUnescape,
        "HTML unescape",
        IconName::Code,
        "Text with entities",
    ),
    (
        Tool::Jwt,
        "JWT decode",
        IconName::Shield,
        "A token, like eyJhbGciOi…",
    ),
    (Tool::JsonFormat, "JSON format", IconName::Braces, "JSON"),
    (Tool::JsonMinify, "JSON minify", IconName::Minimize2, "JSON"),
    (
        Tool::Hash,
        "MD5 and SHA hashes",
        IconName::Hash,
        "Text to hash",
    ),
    (
        Tool::BcryptHash,
        "Bcrypt hash",
        IconName::Lock,
        "Password to hash",
    ),
    (
        Tool::BcryptCheck,
        "Bcrypt check",
        IconName::CheckCircle,
        "The password on the first line, the hash on the second",
    ),
    (
        Tool::Uuid,
        "UUID generator",
        IconName::Layers,
        "How many, 5 if empty",
    ),
    (
        Tool::Password,
        "Password generator",
        IconName::Key,
        "Length, 24 if empty",
    ),
    (
        Tool::Time,
        "Unix time and dates",
        IconName::Clock,
        "1767225600 or 2026-01-01 10:30, now if empty",
    ),
    (Tool::Color, "Color picker", IconName::Palette, "#8f72ff"),
    (
        Tool::Case,
        "Change case",
        IconName::Type,
        "someName, some-name or some name",
    ),
    (
        Tool::Numbers,
        "Number bases",
        IconName::Hash,
        "255, 0xff, 0b1111 or 0o377",
    ),
    (
        Tool::Lines,
        "Sort lines, without repeats",
        IconName::List,
        "One item per line",
    ),
    (
        Tool::Stats,
        "Count words and characters",
        IconName::BarChart,
        "Any text",
    ),
    (
        Tool::Regex,
        "Regex tester",
        IconName::Search,
        "The pattern on the first line, the text below",
    ),
];

pub fn file_sha256(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut chunk = vec![0; 1 << 16];
    loop {
        let count = file.read(&mut chunk)?;
        if count == 0 {
            return Ok(hex(&hash.finalize()));
        }
        hash.update(&chunk[..count]);
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

fn decode64(text: &str) -> Result<Vec<u8>, String> {
    let clean: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '=')
        .map(|c| match c {
            '+' => '-',
            '/' => '_',
            c => c,
        })
        .collect();
    URL_SAFE_NO_PAD
        .decode(clean)
        .map_err(|_| "That is not Base64".to_string())
}

fn words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![String::new()];
    let mut last = ' ';
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if !c.is_alphanumeric() {
            out.push(String::new());
        } else {
            let ends = last.is_uppercase() && chars.peek().is_some_and(|next| next.is_lowercase());
            if c.is_uppercase() && (last.is_lowercase() || last.is_numeric() || ends) {
                out.push(String::new());
            }
            out.last_mut().expect("has a word").extend(c.to_lowercase());
        }
        last = c;
    }
    out.retain(|word| !word.is_empty());
    out
}

pub fn date(time: i64) -> String {
    let days = time.div_euclid(86_400);
    let rest = time.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (
        doy - (153 * mp + 2) / 5 + 1,
        if mp < 10 { mp + 3 } else { mp - 9 },
    );
    let year = yoe + era * 400 + (month <= 2) as i64;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

fn moment(text: &str) -> Option<i64> {
    let (text, offset) = match text
        .rfind(['+', '-'])
        .filter(|at| *at > 9 && text[*at..].contains(':'))
    {
        Some(at) => {
            let (hours, minutes) = text[at + 1..].split_once(':')?;
            let seconds = hours.parse::<i64>().ok()? * 3600 + minutes.parse::<i64>().ok()? * 60;
            (
                &text[..at],
                if text[at..].starts_with('-') {
                    -seconds
                } else {
                    seconds
                },
            )
        }
        None => (text.trim_end_matches('Z'), 0),
    };
    let numbers: Vec<i64> = text
        .split(['-', ' ', 'T', ':', '.', '/'])
        .filter(|part| !part.is_empty())
        .map(|part| part.parse().ok())
        .collect::<Option<_>>()?;
    let [year, month, day, rest @ ..] = numbers.as_slice() else {
        return None;
    };
    if !(1..=12).contains(month) || !(1..=31).contains(day) {
        return None;
    }
    let year = if *month <= 2 { year - 1 } else { *year };
    let era = year.div_euclid(400);
    let yoe = year.rem_euclid(400);
    let doy = (153 * (month + if *month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    let clock = |ix: usize| rest.get(ix).copied().unwrap_or(0);
    let start = days * 86_400;
    let real = date(start)[8..10].parse::<i64>().ok() == Some(*day)
        && clock(0) < 24
        && clock(1) < 60
        && clock(2) < 61;
    real.then(|| start + clock(0) * 3600 + clock(1) * 60 + clock(2) - offset)
}

#[cfg(unix)]
fn local(time: i64) -> Option<String> {
    let mut parts: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&(time as libc::time_t), &mut parts) }.is_null() {
        return None;
    }
    let offset = parts.tm_gmtoff as i64;
    let sign = if offset < 0 { '-' } else { '+' };
    Some(format!(
        "{}{sign}{:02}:{:02}",
        date(time + offset).trim_end_matches('Z'),
        offset.abs() / 3600,
        offset.abs() / 60 % 60
    ))
}

#[cfg(not(unix))]
fn local(_: i64) -> Option<String> {
    None
}

fn entity(text: &str) -> Option<(String, usize)> {
    let end = text.find(';').filter(|end| *end <= 10)?;
    let name = &text[1..end];
    let found = match name.strip_prefix('#') {
        Some(code) => char::from_u32(match code.strip_prefix(['x', 'X']) {
            Some(code) => u32::from_str_radix(code, 16).ok()?,
            None => code.parse().ok()?,
        })?,
        None => {
            let known = [
                ("lt", '<'),
                ("gt", '>'),
                ("quot", '"'),
                ("apos", '\''),
                ("nbsp", '\u{a0}'),
                ("amp", '&'),
                ("copy", '©'),
                ("reg", '®'),
                ("trade", '™'),
                ("hellip", '…'),
                ("mdash", '—'),
                ("ndash", '–'),
                ("euro", '€'),
                ("laquo", '«'),
                ("raquo", '»'),
                ("ldquo", '“'),
                ("rdquo", '”'),
                ("lsquo", '‘'),
                ("rsquo", '’'),
                ("middot", '·'),
                ("bull", '•'),
                ("iexcl", '¡'),
                ("iquest", '¿'),
                ("ntilde", 'ñ'),
                ("Ntilde", 'Ñ'),
                ("aacute", 'á'),
                ("eacute", 'é'),
                ("iacute", 'í'),
                ("oacute", 'ó'),
                ("uacute", 'ú'),
                ("uuml", 'ü'),
            ];
            known.iter().find(|(known, _)| *known == name)?.1
        }
    };
    Some((found.to_string(), end + 1))
}

fn reindent(text: &str, pretty: bool) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    let (mut depth, mut inside, mut escaped) = (0, false, false);
    let mut chars = text.chars().peekable();
    let line = |out: &mut String, depth: usize| {
        if pretty {
            out.push('\n');
            out.extend(std::iter::repeat_n("  ", depth));
        }
    };
    while let Some(c) = chars.next() {
        if inside {
            out.push(c);
            inside = escaped || c != '"';
            escaped = !escaped && c == '\\';
            continue;
        }
        match c {
            c if c.is_whitespace() => {}
            '{' | '[' => {
                while chars.next_if(|next| next.is_whitespace()).is_some() {}
                out.push(c);
                if let Some(close) = chars.next_if(|next| matches!(next, '}' | ']')) {
                    out.push(close);
                } else {
                    depth += 1;
                    line(&mut out, depth);
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                line(&mut out, depth);
                out.push(c);
            }
            ',' => {
                out.push(c);
                line(&mut out, depth);
            }
            ':' => out.push_str(if pretty { ": " } else { ":" }),
            c => {
                inside = c == '"';
                out.push(c);
            }
        }
    }
    out
}

pub fn color_lines(color: u32) -> String {
    let (r, g, b) = channels(color);
    let parts = [r, g, b].map(|channel| channel as f32 / 255.);
    let (most, least) = (
        parts[0].max(parts[1]).max(parts[2]),
        parts[0].min(parts[1]).min(parts[2]),
    );
    let (light, spread) = ((most + least) / 2., most - least);
    let saturation = if spread == 0. {
        0.
    } else {
        spread / (1. - (2. * light - 1.).abs())
    };
    let hue = if spread == 0. {
        0.
    } else if most == parts[0] {
        60. * ((parts[1] - parts[2]) / spread).rem_euclid(6.)
    } else if most == parts[1] {
        60. * ((parts[2] - parts[0]) / spread + 2.)
    } else {
        60. * ((parts[0] - parts[1]) / spread + 4.)
    };
    let linear = parts.map(|channel| {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    });
    let l =
        (0.412_221_46 * linear[0] + 0.536_332_55 * linear[1] + 0.051_445_995 * linear[2]).cbrt();
    let m = (0.211_903_5 * linear[0] + 0.680_699_5 * linear[1] + 0.107_396_96 * linear[2]).cbrt();
    let s = (0.088_302_46 * linear[0] + 0.281_718_85 * linear[1] + 0.629_978_7 * linear[2]).cbrt();
    let lightness = 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s;
    let (a, b2) = (
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    );
    let chroma = (a * a + b2 * b2).sqrt();
    let angle = if chroma < 0.0005 {
        0.
    } else {
        b2.atan2(a).to_degrees().rem_euclid(360.)
    };
    let shine = 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2];
    format!(
        "hex        {}\nrgb        rgb({r} {g} {b})\nhsl        hsl({hue:.0} {:.0}% {:.0}%)\noklch      oklch({:.1}% {chroma:.3} {angle:.1})\non white   {:.2}:1\non black   {:.2}:1",
        to_hex(color),
        saturation * 100.,
        light * 100.,
        lightness * 100.,
        1.05 / (shine + 0.05),
        (shine + 0.05) / 0.05,
    )
}

fn jwt(text: &str) -> Result<String, String> {
    let token = text.trim().trim_start_matches("Bearer ").trim();
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return Err("A JWT has three parts separated by dots".into());
    }
    let read = |part: &str| -> Result<Value, String> {
        serde_json::from_slice(&decode64(part)?)
            .map_err(|_| "One of its parts is not JSON".to_string())
    };
    let (header, body) = (read(parts[0])?, read(parts[1])?);
    let pretty = |value: &Value| serde_json::to_string_pretty(value).unwrap_or_default();
    let mut out = format!(
        "// Header\n{}\n\n// Payload\n{}\n",
        pretty(&header),
        pretty(&body)
    );
    for (claim, name) in [("iat", "Issued"), ("nbf", "Valid from"), ("exp", "Expires")] {
        if let Some(time) = body[claim].as_f64() {
            let _ = write!(
                out,
                "\n// {name}: {} ({})",
                date(time as i64),
                git::ago(time as i64)
            );
        }
    }
    out.push_str("\n// The signature was not checked");
    Ok(out)
}

pub fn convert(tool: Tool, text: &str) -> Result<String, String> {
    let trimmed = text.trim();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64);
    Ok(match tool {
        Tool::Base64Encode => STANDARD.encode(text),
        Tool::Base64Decode => match String::from_utf8(decode64(text)?) {
            Ok(text) => text,
            Err(error) => format!(
                "Binary data, {} bytes:\n{}",
                error.as_bytes().len(),
                hex(error.as_bytes())
            ),
        },
        Tool::UrlEncode => text.bytes().fold(String::new(), |mut out, byte| {
            if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
                out.push(byte as char);
            } else {
                let _ = write!(out, "%{byte:02X}");
            }
            out
        }),
        Tool::UrlDecode => {
            let mut out = Vec::new();
            let bytes = text.as_bytes();
            let mut at = 0;
            while at < bytes.len() {
                let pair = (bytes[at] == b'%')
                    .then(|| {
                        text.get(at + 1..at + 3)
                            .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                    })
                    .flatten();
                out.push(pair.unwrap_or(if bytes[at] == b'+' { b' ' } else { bytes[at] }));
                at += if pair.is_some() { 3 } else { 1 };
            }
            String::from_utf8(out).map_err(|_| "The result is not text".to_string())?
        }
        Tool::HtmlEscape => text
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&#39;"),
        Tool::HtmlUnescape => {
            let (mut out, mut rest) = (String::new(), text);
            while let Some(at) = rest.find('&') {
                out.push_str(&rest[..at]);
                let (found, size) = entity(&rest[at..]).unwrap_or(("&".into(), 1));
                out.push_str(&found);
                rest = &rest[at + size..];
            }
            out + rest
        }
        Tool::Jwt => jwt(text)?,
        Tool::JsonFormat | Tool::JsonMinify => {
            serde_json::from_str::<Value>(text).map_err(|error| error.to_string())?;
            reindent(text, tool == Tool::JsonFormat)
        }
        Tool::Hash => format!(
            "MD5      {}\nSHA-1    {}\nSHA-256  {}\nSHA-512  {}",
            hex(&Md5::digest(text)),
            hex(&Sha1::digest(text)),
            hex(&Sha256::digest(text)),
            hex(&Sha512::digest(text))
        ),
        Tool::BcryptHash => {
            if text.len() > 72 {
                return Err("Bcrypt only uses the first 72 bytes. Use a shorter password.".into());
            } else {
                bcrypt::hash(text, 12).map_err(|error| error.to_string())?
            }
        }
        Tool::BcryptCheck => {
            let (password, hash) = text
                .split_once('\n')
                .ok_or("Write the password, then the hash on the next line")?;
            if bcrypt::verify(password, hash.trim())
                .map_err(|_| "The second line is not a bcrypt hash")?
            {
                "They match".into()
            } else {
                "They do not match".into()
            }
        }
        Tool::Uuid => {
            let count = if trimmed.is_empty() {
                5
            } else {
                trimmed
                    .parse::<usize>()
                    .map_err(|_| "Write how many you need")?
                    .clamp(1, 500)
            };
            let all = |make: fn() -> Uuid| {
                (0..count)
                    .map(|_| make().to_string())
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            format!(
                "{}\n\n// Version 7, sortable by time\n{}",
                all(Uuid::new_v4),
                all(Uuid::now_v7)
            )
        }
        Tool::Password => {
            let length = if trimmed.is_empty() {
                24
            } else {
                trimmed
                    .parse::<usize>()
                    .map_err(|_| "Write the length")?
                    .clamp(4, 200)
            };
            let sets = [
                b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789".as_slice(),
                b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789!#$%&*+-=?@_",
            ];
            let make = |set: &[u8]| {
                let limit = 256 - 256 % set.len();
                let bytes = std::iter::repeat_with(Uuid::new_v4).flat_map(|id| {
                    let bytes = *id.as_bytes();
                    (0..16)
                        .filter(|ix| *ix != 6 && *ix != 8)
                        .map(move |ix| bytes[ix] as usize)
                });
                bytes
                    .filter(|byte| *byte < limit)
                    .map(|byte| set[byte % set.len()] as char)
                    .take(length)
                    .collect::<String>()
            };
            sets.iter()
                .flat_map(|set| {
                    (0..4)
                        .map(|_| make(set))
                        .chain([String::new()])
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
                .join("\n")
                .trim_end()
                .to_string()
        }
        Tool::Time => {
            let time = match trimmed.parse::<f64>() {
                _ if trimmed.is_empty() => now,
                Ok(number) if number.abs() > 1e17 => (number / 1e9) as i64,
                Ok(number) if number.abs() > 1e14 => (number / 1e6) as i64,
                Ok(number) if number.abs() > 1e11 => (number / 1000.) as i64,
                Ok(number) => number as i64,
                Err(_) => {
                    moment(trimmed).ok_or("Write a Unix time or a date like 2026-01-31 10:30")?
                }
            };
            let day = [
                "Thursday",
                "Friday",
                "Saturday",
                "Sunday",
                "Monday",
                "Tuesday",
                "Wednesday",
            ][time.div_euclid(86_400).rem_euclid(7) as usize];
            let left = time - now;
            let ahead = if left >= 2 * 86_400 {
                format!("in {} days", left / 86_400)
            } else if left >= 7200 {
                format!("in {} hours", left / 3600)
            } else {
                format!("in {} minutes", left / 60)
            };
            let here = local(time)
                .map(|text| format!("\nLocal         {text}"))
                .unwrap_or_default();
            format!(
                "UTC           {}{here}\nDay           {day}\nSeconds       {time}\nMilliseconds  {}\nFrom now      {}",
                date(time),
                time * 1000,
                if left > 0 { ahead } else { git::ago(time) }
            )
        }
        Tool::Color => color_lines(from_hex(trimmed).ok_or("Write a color like #8f72ff")?),
        Tool::Case => text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                let words = words(line);
                let title = |word: &String| {
                    word.chars().next().map_or(String::new(), |c| {
                        c.to_uppercase()
                            .chain(word.chars().skip(1))
                            .collect::<String>()
                    })
                };
                let pascal: String = words.iter().map(title).collect();
                let camel = words
                    .iter()
                    .take(1)
                    .cloned()
                    .chain(words.iter().skip(1).map(title))
                    .collect::<String>();
                let all = [
                    ("camelCase", camel),
                    ("PascalCase", pascal),
                    ("snake_case", words.join("_")),
                    ("kebab-case", words.join("-")),
                    ("CONSTANT_CASE", words.join("_").to_uppercase()),
                    (
                        "Title Case",
                        words.iter().map(title).collect::<Vec<_>>().join(" "),
                    ),
                    ("dot.case", words.join(".")),
                ];
                all.iter()
                    .map(|(name, text)| format!("{name:<15}{text}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .collect::<Vec<_>>()
            .join("\n\n"),
        Tool::Numbers => {
            let plain = trimmed.replace(['_', ',', ' '], "").to_lowercase();
            let (sign, clean) = plain
                .strip_prefix('-')
                .map_or(("", plain.as_str()), |rest| ("-", rest));
            let parsed = [("0x", 16), ("0b", 2), ("0o", 8)]
                .iter()
                .find_map(|(start, base)| {
                    Some(i128::from_str_radix(clean.strip_prefix(start)?, *base))
                })
                .unwrap_or_else(|| clean.parse::<i128>())
                .map(|number| number.unsigned_abs());
            let number = parsed.map_err(|_| "Write a whole number")?;
            format!(
                "Decimal  {sign}{number}\nHex      {sign}{number:#x}\nBinary   {sign}{number:#b}\nOctal    {sign}{number:#o}"
            )
        }
        Tool::Lines => {
            let mut lines: Vec<&str> = text
                .lines()
                .filter(|line| !line.trim().is_empty())
                .collect();
            lines.sort_by_key(|line| (line.to_lowercase(), *line));
            lines.dedup();
            lines.join("\n")
        }
        Tool::Stats => format!(
            "Characters  {}\nBytes       {}\nWords       {}\nLines       {}",
            text.chars().count(),
            text.len(),
            text.split_whitespace().count(),
            text.lines().count()
        ),
        Tool::Regex => {
            let (pattern, body) = text
                .split_once('\n')
                .ok_or("Write the pattern, then the text on the next lines")?;
            let pattern = regex::RegexBuilder::new(pattern)
                .multi_line(true)
                .build()
                .map_err(|error| {
                    error
                        .to_string()
                        .lines()
                        .last()
                        .unwrap_or_default()
                        .to_string()
                })?;
            let names: Vec<_> = pattern.capture_names().collect();
            let found: Vec<String> = pattern
                .captures_iter(body)
                .take(500)
                .map(|hit| {
                    let whole = hit.get(0).expect("the whole match");
                    let groups = (1..hit.len()).filter_map(|ix| {
                        Some(format!(
                            "\n          {} = {}",
                            names[ix].map_or(ix.to_string(), str::to_string),
                            hit.get(ix)?.as_str()
                        ))
                    });
                    format!(
                        "Line {:<4} {}{}",
                        body[..whole.start()].matches('\n').count() + 1,
                        whole.as_str(),
                        groups.collect::<String>()
                    )
                })
                .collect();
            if found.is_empty() {
                "No matches".into()
            } else {
                format!(
                    "{} {}\n\n{}",
                    found.len(),
                    if found.len() == 1 { "match" } else { "matches" },
                    found.join("\n")
                )
            }
        }
    })
}

pub struct ToolboxView {
    tool: Tool,
    input: Entity<TextInput>,
    filter: Entity<TextInput>,
    output: Result<String, SharedString>,
    picker: Entity<ColorPicker>,
    working: Option<Task<()>>,
    focus: FocusHandle,
    _subscriptions: [Subscription; 3],
}

impl Focusable for ToolboxView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ToolboxView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new(cx).multiline(14).mono());
        let filter = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Search tools")
                .icon(IconName::Search)
                .compact()
        });
        let picker = cx.new(|cx| ColorPicker::new(0x8f72ff, cx));
        let subscriptions = [
            cx.subscribe(&input, |this, _, event, cx| {
                if *event == TextInputEvent::Changed {
                    this.update(cx);
                }
            }),
            cx.subscribe(&filter, |_, _, _, cx| cx.notify()),
            cx.subscribe(&picker, |this, _, color, cx| {
                this.output = Ok(color_lines(*color));
                cx.notify();
            }),
        ];
        Self {
            tool: Tool::Base64Encode,
            input,
            filter,
            output: Ok(String::new()),
            picker,
            working: None,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    pub fn open(
        &mut self,
        tool: Tool,
        text: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tool = tool;
        let hint = TOOLS
            .iter()
            .find(|(other, ..)| *other == tool)
            .map_or("", |(.., hint)| hint);
        self.input.update(cx, |input, cx| {
            input.set_placeholder(hint, cx);
            if let Some(text) = text {
                input.set_text(text, cx);
            }
            input.focus(window);
        });
        if tool == Tool::Color
            && let Some(color) = from_hex(self.input.read(cx).text())
        {
            self.picker.update(cx, |picker, cx| picker.set(color, cx));
        }
        self.update(cx);
    }

    fn update(&mut self, cx: &mut Context<Self>) {
        let (tool, text) = (self.tool, self.input.read(cx).text().to_string());
        let anything = matches!(tool, Tool::Uuid | Tool::Password | Tool::Time);
        self.working = None;
        if tool == Tool::Color {
            self.output = Ok(color_lines(self.picker.read(cx).color()));
        } else if text.is_empty() && !anything {
            self.output = Ok(String::new());
        } else if matches!(tool, Tool::BcryptHash | Tool::BcryptCheck) {
            let wait = cx
                .background_executor()
                .timer(std::time::Duration::from_millis(250));
            self.working = Some(cx.spawn(async move |this, cx| {
                wait.await;
                let Ok(work) = cx.update(|cx| git::query(cx, move || convert(tool, &text))) else {
                    return;
                };
                let output = work.await;
                this.update(cx, |this, cx| {
                    this.output = output.map_err(Into::into);
                    this.working = None;
                    cx.notify();
                })
                .ok();
            }));
        } else {
            self.output = convert(tool, &text).map_err(Into::into);
        }
        cx.notify();
    }
}

impl Render for ToolboxView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let query = self.filter.read(cx).text().trim().to_lowercase();
        let items = TOOLS
            .iter()
            .enumerate()
            .filter(|(_, (_, name, ..))| name.to_lowercase().contains(&query))
            .map(|(ix, (tool, name, icon, _))| {
                let tool = *tool;
                ListItem::new(("tool", ix))
                    .selected(tool == self.tool)
                    .start_slot(Icon::new(*icon).size(IconSize::Small).color(
                        if tool == self.tool {
                            Color::Accent
                        } else {
                            Color::Muted
                        },
                    ))
                    .child(Label::new(*name).truncate())
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open(tool, None, window, cx)),
                    )
            });
        let items: Vec<_> = items.collect();
        let name = TOOLS
            .iter()
            .find(|(tool, ..)| *tool == self.tool)
            .map_or("", |(_, name, ..)| name);
        let (text, failed) = match &self.output {
            Ok(text) => (text.clone(), false),
            Err(error) => (error.to_string(), true),
        };
        let copied = text.clone();
        let inserted = text.clone();
        let random = matches!(self.tool, Tool::Uuid | Tool::Password);
        let head = |text: &'static str| {
            Label::new(text)
                .size(LabelSize::XSmall)
                .semibold()
                .color(Color::Muted)
        };
        h_flex()
            .track_focus(&self.focus)
            .size_full()
            .items_start()
            .bg(colors.editor)
            .child(
                v_flex()
                    .flex_none()
                    .w(rems_from_px(270.))
                    .h_full()
                    .bg(colors.surface)
                    .border_r_1()
                    .border_color(colors.border_variant)
                    .child(
                        v_flex()
                            .w_full()
                            .p_3()
                            .gap_3()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(Icon::new(IconName::Wrench).color(Color::Muted))
                                    .child(Label::new("Toolbox").size(LabelSize::Large).semibold()),
                            )
                            .child(self.filter.clone()),
                    )
                    .child(
                        ui::Faded::new(
                            "tools",
                            v_flex().size_full().px_1p5().pb_2().children(items),
                        )
                        .color(colors.surface)
                        .flex_1()
                        .min_h_0()
                        .w_full(),
                    ),
            )
            .child(
                v_flex()
                    .id("tool-body")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .p_6()
                    .gap_4()
                    .child(Label::new(name).size(LabelSize::Title).semibold())
                    .child(if self.tool == Tool::Color {
                        h_flex()
                            .items_start()
                            .gap_6()
                            .child(self.picker.clone())
                            .child(
                                div()
                                    .w(rems_from_px(120.))
                                    .h(rems_from_px(150.))
                                    .rounded_lg()
                                    .bg(rgb(self.picker.read(cx).color())),
                            )
                            .into_any_element()
                    } else {
                        v_flex()
                            .w_full()
                            .max_w(rems_from_px(820.))
                            .gap_1p5()
                            .child(head("INPUT"))
                            .child(div().w_full().child(self.input.clone()))
                            .into_any_element()
                    })
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(rems_from_px(820.))
                            .gap_1p5()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(head("RESULT"))
                                    .when(self.working.is_some(), |this| {
                                        this.child(
                                            Spinner::new()
                                                .id("tool-working")
                                                .size(IconSize::XSmall),
                                        )
                                    })
                                    .child(div().flex_1())
                                    .when(random, |this| {
                                        this.child(
                                            Button::new("tool-again", "Again")
                                                .icon(IconName::Refresh)
                                                .size(ButtonSize::Compact)
                                                .on_click(
                                                    cx.listener(|this, _, _, cx| this.update(cx)),
                                                ),
                                        )
                                    })
                                    .child(
                                        Button::new("tool-insert", "Insert in the editor")
                                            .icon(IconName::CornerDownLeft)
                                            .size(ButtonSize::Compact)
                                            .disabled(failed || text.is_empty())
                                            .on_click(move |_, window, cx| {
                                                let text = inserted.clone();
                                                act(window, cx, move |workspace, window, cx| {
                                                    workspace.insert_in_editor(&text, window, cx)
                                                })
                                            }),
                                    )
                                    .child(
                                        Button::new("tool-copy", "Copy")
                                            .icon(IconName::Copy)
                                            .size(ButtonSize::Compact)
                                            .style(ButtonStyle::Filled)
                                            .disabled(failed || text.is_empty())
                                            .on_click(move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    copied.clone(),
                                                ))
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .id("tool-output")
                                    .w_full()
                                    .min_h(rems_from_px(80.))
                                    .p_3()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(if failed {
                                        colors.danger.opacity(0.5)
                                    } else {
                                        colors.border_variant
                                    })
                                    .bg(colors.code_block)
                                    .font_mono(cx)
                                    .text_size(rems_from_px(12.5))
                                    .line_height(rems_from_px(20.))
                                    .text_color(if failed { colors.danger } else { colors.text })
                                    .child(text),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_work() {
        let ok = |tool, text: &str| convert(tool, text).unwrap();
        assert_eq!(ok(Tool::Base64Encode, "hola ñ"), "aG9sYSDDsQ==");
        assert_eq!(ok(Tool::Base64Decode, "aG9sYSDDsQ=="), "hola ñ");
        assert_eq!(
            ok(Tool::UrlDecode, &ok(Tool::UrlEncode, "a b&ñ/%")),
            "a b&ñ/%"
        );
        assert_eq!(
            ok(
                Tool::HtmlUnescape,
                &ok(Tool::HtmlEscape, "<a href='x'>&amp;")
            ),
            "<a href='x'>&amp;"
        );
        assert!(
            ok(Tool::Hash, "abc")
                .contains("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert!(ok(Tool::Hash, "abc").contains("900150983cd24fb0d6963f7d28e17f72"));
        assert!(ok(Tool::Time, "2026-01-31 10:30").contains("Seconds       1769855400"));
        assert!(ok(Tool::Time, "1769855400").contains("2026-01-31T10:30:00Z"));
        assert!(ok(Tool::Time, "1769855400").contains("Saturday"));
        assert_eq!(
            moment("2026-01-31T10:30:00-03:00"),
            Some(1769855400 + 10800)
        );
        assert!(ok(Tool::Case, "someHTTP name").contains("some_http_name"));
        assert!(ok(Tool::Numbers, "0xff").contains("Decimal  255"));
        assert!(
            ok(
                Tool::Jwt,
                "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIiwiZXhwIjoxNzY5ODU1NDAwfQ.x"
            )
            .contains("Expires: 2026-01-31")
        );
        assert_eq!(ok(Tool::Password, "40").lines().next().unwrap().len(), 40);
        assert!(
            color_lines(0xff0000).contains("hsl(0 100% 50%)")
                && color_lines(0xff0000).contains("oklch(62.8% 0.258 29.2)")
        );
        let hash = bcrypt::hash("secret", 4).unwrap();
        assert_eq!(
            ok(
                Tool::HtmlUnescape,
                "a &#8217; &#x27; &ntilde; & &nope; &lt;b&gt;"
            ),
            "a ’ ' ñ & &nope; <b>"
        );
        assert!(
            ok(Tool::Case, "HTTPServer2Go").contains("http_server2_go")
                && ok(Tool::Case, "userID").contains("user_id")
        );
        assert_eq!(
            ok(
                Tool::JsonMinify,
                "{ \"b\" : 12345678901234567890123, \"a\": [ ], \"s\": \"x: , \\\" {\" }"
            ),
            "{\"b\":12345678901234567890123,\"a\":[],\"s\":\"x: , \\\" {\"}"
        );
        assert_eq!(
            ok(Tool::JsonFormat, "{\"a\":[1.0,{}],\"b\":null}"),
            "{\n  \"a\": [\n    1.0,\n    {}\n  ],\n  \"b\": null\n}"
        );
        assert!(
            convert(Tool::JsonFormat, "{a}").is_err()
                && convert(Tool::Time, "2026-02-31").is_err()
                && convert(Tool::BcryptHash, &"x".repeat(80)).is_err()
        );
        assert!(
            ok(Tool::Numbers, "-255").contains("Hex      -0xff")
                && ok(Tool::Numbers, "1 000").contains("1000")
        );
        assert_eq!(ok(Tool::Lines, "a\nA\nb\na\n"), "A\na\nb");
        assert!(ok(Tool::Time, "1769855400000000").contains("Seconds       1769855400"));
        assert!(
            ok(Tool::Regex, "(?<y>\\d{4})-(\\d+)\nx\non 2026-01")
                .contains("1 match\n\nLine 2    2026-01\n          y = 2026\n          2 = 01")
        );
        assert_eq!(KEYS.len(), TOOLS.len());
        assert_eq!(
            ok(Tool::BcryptCheck, &format!("secret\n{hash}")),
            "They match"
        );
    }
}
