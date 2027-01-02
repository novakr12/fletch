use crate::now_unix_secs;

const MAX_QUERY_LEN: usize = 500;
const MAX_EXACT_INTEGER: f64 = 9_007_199_254_740_992.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstantResult {
    pub display: String,
    pub subtitle: String,
    pub copy_value: String,
    pub color_swatch: Option<[u8; 3]>,
}

/// Evaluate a query as a color, time/timestamp, unit conversion, percentage,
/// or mathematical expression. Returns `None` if the query is not recognized
/// or is just a plain short number (to avoid hijacking app/file search).
pub fn evaluate(query: &str) -> Option<InstantResult> {
    let trimmed = query.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_QUERY_LEN || trimmed.eq_ignore_ascii_case("e") {
        return None;
    }

    if let Some(color) = eval_color(trimmed) {
        return Some(color);
    }
    if let Some(time) = eval_time(trimmed) {
        return Some(time);
    }
    if let Some(unit) = eval_unit_conversion(trimmed) {
        return Some(unit);
    }
    if let Some(pct) = eval_percentage(trimmed) {
        return Some(pct);
    }
    eval_math(trimmed)
}

/// Turn a result into zero when it is only rounding noise next to `scale`, the
/// size of the numbers it was computed from.
fn drop_noise(value: f64, scale: f64) -> f64 {
    if value.abs() < 1e-12 && value.abs() <= 1e-14 * scale.abs() {
        0.0
    } else {
        value
    }
}

fn format_number(value: f64) -> String {
    if !value.is_finite() {
        return value.to_string();
    }
    let abs = value.abs();
    if abs > MAX_EXACT_INTEGER || (abs > 0.0 && abs < 1e-6) {
        let s = format!("{value:.6e}");
        return s;
    }
    let places = if abs >= 1e12 { 3 } else { 8 };
    let formatted = format!("{value:.places$}");
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" || trimmed.is_empty() {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

// ---------------------------------------------------------------------------
// Color utilities
// ---------------------------------------------------------------------------

fn eval_color(input: &str) -> Option<InstantResult> {
    let (r, g, b, a) = parse_hex_color(input).or_else(|| parse_rgb_color(input))?;
    let hex = if let Some(alpha) = a {
        format!("#{r:02X}{g:02X}{b:02X}{alpha:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}")
    };
    let (h, s, l) = rgb_to_hsl(r, g, b);
    let subtitle = format!("rgb({r}, {g}, {b})  ·  hsl({h:.0}, {s:.0}%, {l:.0}%)");
    Some(InstantResult {
        display: hex.clone(),
        subtitle,
        copy_value: hex,
        color_swatch: Some([r, g, b]),
    })
}

fn parse_hex_color(input: &str) -> Option<(u8, u8, u8, Option<u8>)> {
    let hex = input.strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        3 => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            Some((r, g, b, None))
        }
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some((r, g, b, None))
        }
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            Some((r, g, b, Some(a)))
        }
        _ => None,
    }
}

fn parse_rgb_color(input: &str) -> Option<(u8, u8, u8, Option<u8>)> {
    let lower = input.to_ascii_lowercase();
    let inner = lower
        .strip_prefix("rgb(")
        .or_else(|| lower.strip_prefix("rgba("))?
        .strip_suffix(')')?;
    let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
    if parts.len() != 3 && parts.len() != 4 {
        return None;
    }
    let r = parts[0].parse::<u8>().ok()?;
    let g = parts[1].parse::<u8>().ok()?;
    let b = parts[2].parse::<u8>().ok()?;
    let a = if parts.len() == 4 {
        let af = parts[3].parse::<f64>().ok()?;
        if !(0.0..=1.0).contains(&af) {
            return None;
        }
        Some((af * 255.0).round() as u8)
    } else {
        None
    };
    Some((r, g, b, a))
}

fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
    let rf = f64::from(r) / 255.0;
    let gf = f64::from(g) / 255.0;
    let bf = f64::from(b) / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;
    let l = (max + min) / 2.0;

    if delta.abs() < 1e-10 {
        return (0.0, 0.0, l * 100.0);
    }

    let s = delta / (1.0 - (2.0 * l - 1.0).abs());
    let h = if (max - rf).abs() < 1e-10 {
        60.0 * (((gf - bf) / delta).rem_euclid(6.0))
    } else if (max - gf).abs() < 1e-10 {
        60.0 * (((bf - rf) / delta) + 2.0)
    } else {
        60.0 * (((rf - gf) / delta) + 4.0)
    };
    (h, s * 100.0, l * 100.0)
}

// ---------------------------------------------------------------------------
// Time / Unix timestamp utilities
// ---------------------------------------------------------------------------

fn eval_time(input: &str) -> Option<InstantResult> {
    let lower = input.to_ascii_lowercase();
    match lower.as_str() {
        "now" | "utc" | "timestamp" | "unix" => {
            let secs = now_unix_secs();
            let iso = format_unix_utc(secs);
            if lower == "timestamp" || lower == "unix" {
                Some(InstantResult {
                    display: secs.to_string(),
                    subtitle: format!("UTC {iso}"),
                    copy_value: secs.to_string(),
                    color_swatch: None,
                })
            } else {
                Some(InstantResult {
                    display: iso.clone(),
                    subtitle: format!("Unix {secs}"),
                    copy_value: iso,
                    color_swatch: None,
                })
            }
        }
        _ => {
            if !input.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            if input.len() == 10 {
                let secs = input.parse::<u64>().ok()?;
                if !(1_000_000_000..=4_102_444_800).contains(&secs) {
                    return None;
                }
                let iso = format_unix_utc(secs);
                Some(InstantResult {
                    display: iso.clone(),
                    subtitle: format!("Unix timestamp ({secs} s)"),
                    copy_value: iso,
                    color_swatch: None,
                })
            } else if input.len() == 13 {
                let ms = input.parse::<u64>().ok()?;
                let secs = ms / 1000;
                if !(1_000_000_000..=4_102_444_800).contains(&secs) {
                    return None;
                }
                let iso = format_unix_utc(secs);
                Some(InstantResult {
                    display: format!("{iso} UTC"),
                    subtitle: format!("Unix timestamp ({ms} ms)"),
                    copy_value: iso,
                    color_swatch: None,
                })
            } else {
                None
            }
        }
    }
}

/// Convert Unix seconds to ISO-8601 UTC string using Howard Hinnant's civil calendar algorithm.
pub fn format_unix_utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let time_of_day = secs % 86_400;
    let hour = time_of_day / 3600;
    let minute = (time_of_day % 3600) / 60;
    let second = time_of_day % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
}

// ---------------------------------------------------------------------------
// Unit conversions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnitCategory {
    Length,
    Mass,
    Temp,
    Data,
    Time,
    Speed,
}

#[derive(Debug, Clone, Copy)]
struct UnitSpec {
    category: UnitCategory,
    /// Factor to convert to base unit (ignored for `Temp`).
    to_base: f64,
    label: &'static str,
}

fn lookup_unit(raw: &str) -> Option<UnitSpec> {
    let u = raw.to_ascii_lowercase();
    let spec = match u.as_str() {
        // Length (base: meter)
        "mm" | "millimeter" | "millimeters" => UnitSpec {
            category: UnitCategory::Length,
            to_base: 0.001,
            label: "mm",
        },
        "cm" | "centimeter" | "centimeters" => UnitSpec {
            category: UnitCategory::Length,
            to_base: 0.01,
            label: "cm",
        },
        "m" | "meter" | "meters" => UnitSpec {
            category: UnitCategory::Length,
            to_base: 1.0,
            label: "m",
        },
        "km" | "kilometer" | "kilometers" => UnitSpec {
            category: UnitCategory::Length,
            to_base: 1_000.0,
            label: "km",
        },
        "in" | "inch" | "inches" => UnitSpec {
            category: UnitCategory::Length,
            to_base: 0.0254,
            label: "in",
        },
        "ft" | "foot" | "feet" => UnitSpec {
            category: UnitCategory::Length,
            to_base: 0.3048,
            label: "ft",
        },
        "yd" | "yard" | "yards" => UnitSpec {
            category: UnitCategory::Length,
            to_base: 0.9144,
            label: "yd",
        },
        "mi" | "mile" | "miles" => UnitSpec {
            category: UnitCategory::Length,
            to_base: 1_609.344,
            label: "mi",
        },
        // Mass (base: kilogram)
        "mg" | "milligram" | "milligrams" => UnitSpec {
            category: UnitCategory::Mass,
            to_base: 1e-6,
            label: "mg",
        },
        "g" | "gram" | "grams" => UnitSpec {
            category: UnitCategory::Mass,
            to_base: 0.001,
            label: "g",
        },
        "kg" | "kilogram" | "kilograms" => UnitSpec {
            category: UnitCategory::Mass,
            to_base: 1.0,
            label: "kg",
        },
        "t" | "tonne" | "tonnes" => UnitSpec {
            category: UnitCategory::Mass,
            to_base: 1_000.0,
            label: "t",
        },
        "oz" | "ounce" | "ounces" => UnitSpec {
            category: UnitCategory::Mass,
            to_base: 0.028_349_523_125,
            label: "oz",
        },
        "lb" | "lbs" | "pound" | "pounds" => UnitSpec {
            category: UnitCategory::Mass,
            to_base: 0.453_592_37,
            label: "lb",
        },
        // Temperature (special)
        "c" | "°c" | "celsius" => UnitSpec {
            category: UnitCategory::Temp,
            to_base: 0.0,
            label: "°C",
        },
        "f" | "°f" | "fahrenheit" => UnitSpec {
            category: UnitCategory::Temp,
            to_base: 1.0,
            label: "°F",
        },
        "k" | "kelvin" => UnitSpec {
            category: UnitCategory::Temp,
            to_base: 2.0,
            label: "K",
        },
        // Data (base: byte)
        "b" | "byte" | "bytes" => UnitSpec {
            category: UnitCategory::Data,
            to_base: 1.0,
            label: "B",
        },
        "kb" => UnitSpec {
            category: UnitCategory::Data,
            to_base: 1_000.0,
            label: "KB",
        },
        "mb" => UnitSpec {
            category: UnitCategory::Data,
            to_base: 1_000_000.0,
            label: "MB",
        },
        "gb" => UnitSpec {
            category: UnitCategory::Data,
            to_base: 1_000_000_000.0,
            label: "GB",
        },
        "tb" => UnitSpec {
            category: UnitCategory::Data,
            to_base: 1_000_000_000_000.0,
            label: "TB",
        },
        "pb" => UnitSpec {
            category: UnitCategory::Data,
            to_base: 1_000_000_000_000_000.0,
            label: "PB",
        },
        "kib" => UnitSpec {
            category: UnitCategory::Data,
            to_base: 1_024.0,
            label: "KiB",
        },
        "mib" => UnitSpec {
            category: UnitCategory::Data,
            to_base: 1_048_576.0,
            label: "MiB",
        },
        "gib" => UnitSpec {
            category: UnitCategory::Data,
            to_base: 1_073_741_824.0,
            label: "GiB",
        },
        "tib" => UnitSpec {
            category: UnitCategory::Data,
            to_base: 1_099_511_627_776.0,
            label: "TiB",
        },
        // Time (base: second)
        "ms" | "millisecond" | "milliseconds" => UnitSpec {
            category: UnitCategory::Time,
            to_base: 0.001,
            label: "ms",
        },
        "s" | "sec" | "secs" | "second" | "seconds" => UnitSpec {
            category: UnitCategory::Time,
            to_base: 1.0,
            label: "s",
        },
        "min" | "mins" | "minute" | "minutes" => UnitSpec {
            category: UnitCategory::Time,
            to_base: 60.0,
            label: "min",
        },
        "h" | "hr" | "hrs" | "hour" | "hours" => UnitSpec {
            category: UnitCategory::Time,
            to_base: 3_600.0,
            label: "h",
        },
        "d" | "day" | "days" => UnitSpec {
            category: UnitCategory::Time,
            to_base: 86_400.0,
            label: "d",
        },
        "wk" | "week" | "weeks" => UnitSpec {
            category: UnitCategory::Time,
            to_base: 604_800.0,
            label: "wk",
        },
        // Speed (base: m/s)
        "m/s" | "mps" => UnitSpec {
            category: UnitCategory::Speed,
            to_base: 1.0,
            label: "m/s",
        },
        "km/h" | "kmh" | "kph" => UnitSpec {
            category: UnitCategory::Speed,
            to_base: 1.0 / 3.6,
            label: "km/h",
        },
        "mph" => UnitSpec {
            category: UnitCategory::Speed,
            to_base: 0.447_04,
            label: "mph",
        },
        "kn" | "knot" | "knots" => UnitSpec {
            category: UnitCategory::Speed,
            to_base: 1_852.0 / 3_600.0,
            label: "kn",
        },
        _ => return None,
    };
    Some(spec)
}

fn convert_temperature(value: f64, from_id: f64, to_id: f64) -> f64 {
    let celsius = match from_id as u8 {
        0 => value,
        1 => (value - 32.0) * 5.0 / 9.0,
        _ => value - 273.15,
    };
    match to_id as u8 {
        0 => celsius,
        1 => celsius * 9.0 / 5.0 + 32.0,
        _ => celsius + 273.15,
    }
}

fn parse_quantity(raw: &str) -> Option<f64> {
    let is_decimal_comma = raw.split_once(',').is_some_and(|(whole, rest)| {
        let whole = whole.trim_start_matches(['+', '-']);
        let group = rest.split('.').next().unwrap_or(rest);
        !rest.contains(',') && (group.len() != 3 || whole.len() > 3 || whole.starts_with('0'))
    });
    raw.replace(',', if is_decimal_comma { "." } else { "" })
        .parse()
        .ok()
}

fn eval_unit_conversion(input: &str) -> Option<InstantResult> {
    let tokens: Vec<&str> = input.split_whitespace().collect();
    let (num_str, from_str, to_str) = match tokens.as_slice() {
        [num, from, kw, to] if kw.eq_ignore_ascii_case("to") || kw.eq_ignore_ascii_case("in") => {
            (*num, *from, *to)
        }
        [num_from, kw, to] if kw.eq_ignore_ascii_case("to") || kw.eq_ignore_ascii_case("in") => {
            let split = num_from.find(|c: char| {
                !(c.is_ascii_digit() || c == '.' || c == ',' || c == '-' || c == '+')
            })?;
            if split == 0 {
                return None;
            }
            (&num_from[..split], &num_from[split..], *to)
        }
        _ => return None,
    };

    let value = parse_quantity(num_str)?;
    if !value.is_finite() {
        return None;
    }
    let from = lookup_unit(from_str)?;
    let to = lookup_unit(to_str)?;
    if from.category != to.category {
        return None;
    }

    let converted = if from.category == UnitCategory::Temp {
        drop_noise(convert_temperature(value, from.to_base, to.to_base), 273.15)
    } else {
        value * from.to_base / to.to_base
    };
    if !converted.is_finite() {
        return None;
    }

    let num_fmt = format_number(converted);
    Some(InstantResult {
        display: format!("{num_fmt} {}", to.label),
        subtitle: format!("{} {} → {}", format_number(value), from.label, to.label),
        copy_value: num_fmt,
        color_swatch: None,
    })
}

// ---------------------------------------------------------------------------
// Percentages: "X% of Y", "X + Y%", "X - Y%"
// ---------------------------------------------------------------------------

fn eval_percentage(input: &str) -> Option<InstantResult> {
    let lower = input.to_ascii_lowercase();
    if let Some((left, right)) = lower.split_once("% of ") {
        let pct = left.trim().parse::<f64>().ok()?;
        let base = parse_math_value(right.trim())?;
        let val = (pct / 100.0) * base;
        if !pct.is_finite() || !base.is_finite() || !val.is_finite() {
            return None;
        }
        let out = format_number(val);
        return Some(InstantResult {
            display: out.clone(),
            subtitle: format!("{}% of {}", format_number(pct), format_number(base)),
            copy_value: out,
            color_swatch: None,
        });
    }

    if let Some((left, right)) = input.rsplit_once('+')
        && let Some(pct_str) = right.trim().strip_suffix('%')
        && let (Some(base), Ok(pct)) =
            (parse_math_value(left.trim()), pct_str.trim().parse::<f64>())
    {
        let val = base * (1.0 + pct / 100.0);
        if !pct.is_finite() || !base.is_finite() || !val.is_finite() {
            return None;
        }
        let out = format_number(val);
        return Some(InstantResult {
            display: out.clone(),
            subtitle: format!("{} + {}%", format_number(base), format_number(pct)),
            copy_value: out,
            color_swatch: None,
        });
    }

    if let Some((left, right)) = input.rsplit_once('-')
        && let Some(pct_str) = right.trim().strip_suffix('%')
        && let (Some(base), Ok(pct)) =
            (parse_math_value(left.trim()), pct_str.trim().parse::<f64>())
    {
        let val = base * (1.0 - pct / 100.0);
        if !pct.is_finite() || !base.is_finite() || !val.is_finite() {
            return None;
        }
        let out = format_number(val);
        return Some(InstantResult {
            display: out.clone(),
            subtitle: format!("{} - {}%", format_number(base), format_number(pct)),
            copy_value: out,
            color_swatch: None,
        });
    }

    None
}

// ---------------------------------------------------------------------------
// Recursive-descent math expression parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f64, bool), // (value, is_base_literal)
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    LParen,
    RParen,
    Comma,
}

fn tokenize(input: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let bytes = input.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        let ch = input[i..].chars().next()?;
        let ch_len = ch.len_utf8();
        if ch.is_whitespace() {
            i += ch_len;
            continue;
        }
        match ch {
            '+' => {
                tokens.push(Token::Plus);
                i += ch_len;
            }
            '-' => {
                tokens.push(Token::Minus);
                i += ch_len;
            }
            '*' | '×' => {
                tokens.push(Token::Star);
                i += ch_len;
            }
            '/' | '÷' => {
                tokens.push(Token::Slash);
                i += ch_len;
            }
            '%' => {
                tokens.push(Token::Percent);
                i += ch_len;
            }
            '^' => {
                tokens.push(Token::Caret);
                i += ch_len;
            }
            '(' => {
                tokens.push(Token::LParen);
                i += ch_len;
            }
            ')' => {
                tokens.push(Token::RParen);
                i += ch_len;
            }
            ',' => {
                tokens.push(Token::Comma);
                i += ch_len;
            }
            '0' if i + 2 <= bytes.len()
                && matches!(bytes[i + 1] as char, 'x' | 'X' | 'b' | 'B' | 'o' | 'O') =>
            {
                let prefix = (bytes[i + 1] as char).to_ascii_lowercase();
                let radix = match prefix {
                    'x' => 16,
                    'b' => 2,
                    _ => 8,
                };
                i += 2;
                let start = i;
                while i < bytes.len()
                    && ((bytes[i] as char).is_digit(radix) || bytes[i] as char == '_')
                {
                    i += 1;
                }
                let raw = input[start..i].replace('_', "");
                if raw.is_empty() {
                    return None;
                }
                let val = u128::from_str_radix(&raw, radix).ok()?;
                tokens.push(Token::Number(val as f64, true));
            }
            c if c.is_ascii_digit() || c == '.' => {
                let start = i;
                let mut seen_dot = c == '.';
                i += 1;
                while i < bytes.len() {
                    let nc = bytes[i] as char;
                    if nc.is_ascii_digit() || nc == '_' {
                        i += 1;
                    } else if nc == '.' && !seen_dot {
                        seen_dot = true;
                        i += 1;
                    } else {
                        break;
                    }
                }
                if i < bytes.len() && matches!(bytes[i] as char, 'e' | 'E') {
                    let exp_start = i;
                    i += 1;
                    if i < bytes.len() && matches!(bytes[i] as char, '+' | '-') {
                        i += 1;
                    }
                    let digits_start = i;
                    while i < bytes.len() && (bytes[i] as char).is_ascii_digit() {
                        i += 1;
                    }
                    if i == digits_start {
                        i = exp_start;
                    }
                }
                let raw = input[start..i].replace('_', "");
                let val = raw.parse::<f64>().ok()?;
                tokens.push(Token::Number(val, false));
            }
            c if c.is_ascii_alphabetic() => {
                let start = i;
                i += 1;
                while i < bytes.len()
                    && ((bytes[i] as char).is_ascii_alphanumeric() || bytes[i] as char == '_')
                {
                    i += 1;
                }
                tokens.push(Token::Ident(input[start..i].to_ascii_lowercase()));
            }
            _ => return None,
        }
    }

    Some(tokens)
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    interesting: bool,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next_token(&mut self) -> Option<Token> {
        let tok = self.tokens.get(self.pos).cloned();
        if tok.is_some() {
            self.pos += 1;
        }
        tok
    }

    fn parse_expr(&mut self) -> Option<f64> {
        let mut left = self.parse_term()?;
        let mut scale = left.abs();
        while let Some(tok) = self.peek() {
            let sign = match tok {
                Token::Plus => 1.0,
                Token::Minus => -1.0,
                _ => break,
            };
            self.pos += 1;
            self.interesting = true;
            let addend = self.parse_addend(left)?;
            scale = scale.max(left.abs()).max(addend.abs());
            left = drop_noise(left + sign * addend, scale);
            if left == 0.0 {
                scale = 0.0;
            }
        }
        Some(left)
    }

    fn parse_addend(&mut self, total: f64) -> Option<f64> {
        let first = self.parse_unary()?;
        let is_percent = matches!(self.peek(), Some(Token::Percent))
            && matches!(
                self.tokens.get(self.pos + 1),
                None | Some(Token::Plus | Token::Minus | Token::RParen)
            );
        if is_percent {
            self.pos += 1;
            return Some(total * first / 100.0);
        }
        self.parse_term_from(first)
    }

    fn parse_term(&mut self) -> Option<f64> {
        let first = self.parse_unary()?;
        self.parse_term_from(first)
    }

    fn parse_term_from(&mut self, mut left: f64) -> Option<f64> {
        while let Some(tok) = self.peek() {
            match tok {
                Token::Star => {
                    self.pos += 1;
                    self.interesting = true;
                    left *= self.parse_unary()?;
                }
                Token::Slash => {
                    self.pos += 1;
                    self.interesting = true;
                    let rhs = self.parse_unary()?;
                    if rhs == 0.0 {
                        return None;
                    }
                    left /= rhs;
                }
                Token::Percent => {
                    self.pos += 1;
                    self.interesting = true;
                    let rhs = self.parse_unary()?;
                    if rhs == 0.0 {
                        return None;
                    }
                    left %= rhs;
                }
                _ => break,
            }
        }
        Some(left)
    }

    fn parse_unary(&mut self) -> Option<f64> {
        match self.peek() {
            Some(Token::Plus) => {
                self.pos += 1;
                self.parse_unary()
            }
            Some(Token::Minus) => {
                self.pos += 1;
                self.interesting = true;
                Some(-self.parse_unary()?)
            }
            _ => self.parse_power(),
        }
    }

    fn parse_power(&mut self) -> Option<f64> {
        let base = self.parse_primary()?;
        if matches!(self.peek(), Some(Token::Caret)) {
            self.pos += 1;
            self.interesting = true;
            let exp = self.parse_unary()?;
            return Some(base.powf(exp));
        }
        Some(base)
    }

    fn parse_primary(&mut self) -> Option<f64> {
        match self.next_token()? {
            Token::Number(val, is_base) => {
                if is_base {
                    self.interesting = true;
                }
                Some(val)
            }
            Token::LParen => {
                self.interesting = true;
                let val = self.parse_expr()?;
                match self.next_token() {
                    Some(Token::RParen) => Some(val),
                    _ => None,
                }
            }
            Token::Ident(name) => {
                if matches!(self.peek(), Some(Token::LParen)) {
                    self.pos += 1;
                    self.interesting = true;
                    let arg = self.parse_expr()?;
                    if matches!(self.peek(), Some(Token::Comma)) {
                        // Only single-arg functions are supported currently.
                        return None;
                    }
                    if !matches!(self.next_token(), Some(Token::RParen)) {
                        return None;
                    }
                    eval_function(&name, arg)
                } else {
                    match name.as_str() {
                        "pi" => {
                            self.interesting = true;
                            Some(std::f64::consts::PI)
                        }
                        "e" => {
                            self.interesting = true;
                            Some(std::f64::consts::E)
                        }
                        "tau" => {
                            self.interesting = true;
                            Some(std::f64::consts::TAU)
                        }
                        _ => None,
                    }
                }
            }
            _ => None,
        }
    }
}

fn eval_function(name: &str, x: f64) -> Option<f64> {
    let val = match name {
        "sqrt" => x.sqrt(),
        "abs" => x.abs(),
        "sin" => drop_noise(x.sin(), x),
        "cos" => drop_noise(x.cos(), x),
        "tan" => drop_noise(x.tan(), x),
        "asin" => x.asin(),
        "acos" => x.acos(),
        "atan" => x.atan(),
        "ln" => x.ln(),
        "log" | "log10" => x.log10(),
        "log2" => x.log2(),
        "floor" => x.floor(),
        "ceil" => x.ceil(),
        "round" => x.round(),
        "exp" => x.exp(),
        _ => return None,
    };
    val.is_finite().then_some(val)
}

fn parse_math_value(input: &str) -> Option<f64> {
    let tokens = tokenize(input)?;
    let mut parser = Parser {
        tokens,
        pos: 0,
        interesting: false,
    };
    let val = parser.parse_expr()?;
    (parser.pos == parser.tokens.len() && val.is_finite()).then_some(val)
}

fn eval_math(input: &str) -> Option<InstantResult> {
    let tokens = tokenize(input)?;
    if tokens.is_empty() {
        return None;
    }
    let has_base_literal = tokens.iter().any(|t| matches!(t, Token::Number(_, true)));
    let mut parser = Parser {
        tokens,
        pos: 0,
        interesting: false,
    };
    let value = parser.parse_expr()?;
    if parser.pos != parser.tokens.len() || !value.is_finite() {
        return None;
    }
    if !parser.interesting {
        return None;
    }

    let formatted = format_number(value);
    let subtitle = if has_base_literal && value >= 0.0 && value.fract() == 0.0 && value <= 1e15 {
        let int = value as u64;
        format!("0x{int:X}  ·  0b{int:b}  ·  0o{int:o}")
    } else {
        input.to_string()
    };

    Some(InstantResult {
        display: formatted.clone(),
        subtitle,
        copy_value: formatted,
        color_swatch: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn math_expressions_and_functions() {
        assert_eq!(evaluate("2 + 3 * 4").expect("expr").display, "14");
        assert_eq!(evaluate("(2 + 3) * 4").expect("parens").display, "20");
        assert_eq!(evaluate("2 ^ 3 ^ 2").expect("right assoc").display, "512");
        assert_eq!(evaluate("sqrt(144)").expect("sqrt").display, "12");
        assert_eq!(evaluate("log2(1024)").expect("log2").display, "10");
        assert_eq!(evaluate("0xff").expect("hex").display, "255");
        assert_eq!(evaluate("0b1010").expect("bin").display, "10");
        assert_eq!(evaluate("0o77").expect("oct").display, "63");
        assert_eq!(evaluate("10 % 3").expect("mod").display, "1");
        assert_eq!(evaluate("0.1 + 0.2").expect("float clean").display, "0.3");
        assert_eq!(evaluate("2 × 3").expect("utf8 mul").display, "6");
        assert_eq!(evaluate("6 ÷ 2").expect("utf8 div").display, "3");
        assert!(evaluate("שלום").is_none());
        assert!(evaluate("1 / 0").is_none());
    }

    #[test]
    fn tiny_results_are_kept_but_rounding_noise_is_zero() {
        for (query, display) in [
            ("6.626e-34 * 3e8", "1.987800e-25"),
            ("1.6e-19*2", "3.200000e-19"),
            ("1.6e-19 + 1.6e-19", "3.200000e-19"),
            ("1 - 1 + 1e-19", "1.000000e-19"),
            ("sin(1e-15)", "1.000000e-15"),
            ("1 byte to pb", "1.000000e-15 PB"),
            ("0.1 + 0.2 - 0.3", "0"),
            ("10000.1 - 10000 - 0.1", "0"),
            ("sqrt(2) * sqrt(2) - 2", "0"),
            ("sin(pi)", "0"),
            ("cos(pi / 2)", "0"),
            ("tan(100 * pi)", "0"),
            ("-459.67 f to k", "0 K"),
            ("1e15 - 999999999999999", "1"),
        ] {
            assert_eq!(evaluate(query).expect(query).display, display, "{query}");
        }
    }

    #[test]
    fn plain_short_numbers_are_ignored() {
        assert!(evaluate("42").is_none());
        assert!(evaluate("2026").is_none());
        assert!(evaluate("firefox").is_none());
    }

    #[test]
    fn percentages_evaluate_properly() {
        assert_eq!(evaluate("15% of 200").expect("pct of").display, "30");
        assert_eq!(evaluate("100 + 20%").expect("pct add").display, "120");
        assert_eq!(evaluate("100 - 25%").expect("pct sub").display, "75");
        assert!(evaluate("100 + nan%").is_none());
        assert!(evaluate("inf% of 100").is_none());
    }

    #[test]
    fn unit_conversions_cover_categories() {
        assert_eq!(evaluate("1 km to m").expect("len").display, "1000 m");
        assert_eq!(
            evaluate("1,000km to m").expect("comma len").display,
            "1000000 m"
        );
        assert!(evaluate("nan c to f").is_none());
        assert!(evaluate("inf km to m").is_none());
        assert_eq!(evaluate("100 c to f").expect("temp").display, "212 °F");
        assert_eq!(evaluate("32 f in c").expect("temp2").display, "0 °C");
        assert_eq!(evaluate("1 gib to mib").expect("data").display, "1024 MiB");
        assert_eq!(evaluate("2 h to min").expect("time").display, "120 min");
        assert_eq!(evaluate("1 kg to g").expect("mass").display, "1000 g");
        assert_eq!(evaluate("36 km/h to m/s").expect("speed").display, "10 m/s");
        assert!(evaluate("5 km to kg").is_none());
    }

    #[test]
    fn color_and_time_results() {
        let c = evaluate("#ff0000").expect("hex color");
        assert_eq!(c.display, "#FF0000");
        assert_eq!(c.color_swatch, Some([255, 0, 0]));

        let c3 = evaluate("#0f8").expect("short hex");
        assert_eq!(c3.color_swatch, Some([0, 255, 136]));

        let rgb = evaluate("rgb(12, 34, 56)").expect("rgb");
        assert_eq!(rgb.display, "#0C2238");

        assert!(evaluate("now").is_some());
        assert!(evaluate("utc").is_some());
        let ts = evaluate("1700000000").expect("unix ts");
        assert_eq!(ts.display, "2023-11-14T22:13:20Z");
        let ts_ms = evaluate("1700000000000").expect("unix ms");
        assert!(ts_ms.display.starts_with("2023-11-14T22:13:20Z"));
    }

    #[test]
    fn commas_are_decimal_or_thousands() {
        assert_eq!(
            evaluate("1,5 km to m").expect("decimal comma").display,
            "1500 m"
        );
        assert_eq!(
            evaluate("0,5 kg to g").expect("decimal mass").display,
            "500 g"
        );
        assert_eq!(
            evaluate("0,125 km to m")
                .expect("three digit decimal")
                .display,
            "125 m"
        );
        assert_eq!(
            evaluate("1234,567 km to m")
                .expect("decimal after four digits")
                .display,
            "1234567 m"
        );
        assert_eq!(
            evaluate("-0,125 km to m")
                .expect("negative decimal")
                .display,
            "-125 m"
        );
        assert_eq!(evaluate("1,5km to m").expect("no space").display, "1500 m");
        assert_eq!(
            evaluate("1,500 m to km").expect("thousands").display,
            "1.5 km"
        );
        assert_eq!(
            evaluate("1,500.5 m to mm").expect("mixed").display,
            "1500500 mm"
        );
        assert_eq!(
            evaluate("1,234,567 m to km").expect("grouped").display,
            "1234.567 km"
        );
        assert!(evaluate("1,5.3 km to m").is_none());
    }

    #[test]
    fn percent_in_a_chain_uses_the_running_total() {
        assert_eq!(evaluate("100 + 10% + 5").expect("chain add").display, "115");
        assert_eq!(evaluate("50 + 8% + 5").expect("chain small").display, "59");
        assert_eq!(evaluate("100 - 10% - 5").expect("chain sub").display, "85");
        assert_eq!(
            evaluate("100 + 10% + 10%").expect("chain twice").display,
            "121"
        );
        assert_eq!(evaluate("100 + 10%").expect("plain pct").display, "110");
        assert_eq!(
            evaluate("(100 + 10%) * 2").expect("pct in parens").display,
            "220"
        );
        assert_eq!(evaluate("10 % -3").expect("mod negative").display, "1");
        assert_eq!(evaluate("100 + 10 % 3").expect("mod in sum").display, "101");
    }

    #[test]
    fn whole_numbers_are_shown_in_full() {
        assert_eq!(
            evaluate("123456789 * 98765").expect("big product").display,
            (123_456_789_u64 * 98_765).to_string()
        );
        assert_eq!(
            evaluate("0xFFFFFFFFFFFF").expect("hex big").display,
            "281474976710655"
        );
        assert_eq!(
            evaluate("1 tb to b").expect("terabyte").display,
            "1000000000000 B"
        );
        assert_eq!(
            evaluate("2 ^ 53").expect("exact power").display,
            "9007199254740992"
        );
        assert!(evaluate("2 ^ 60").expect("sci power").display.contains('e'));
        assert_eq!(
            evaluate("1000000000000 + 10%").expect("big pct").display,
            "1100000000000"
        );
    }

    #[test]
    fn lone_e_and_very_long_input_are_ignored() {
        assert!(evaluate("e").is_none());
        assert!(evaluate("E").is_none());
        assert!(evaluate("e * 2").is_some());
        assert!(evaluate(&"(".repeat(20_000)).is_none());
        assert!(evaluate(&format!("1{}", " + 1".repeat(200))).is_none());
    }
}
