use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Format {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decimals: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suffix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub separator: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact: Option<bool>,
}

impl Format {
    pub fn over(&self, base: &Self) -> Self {
        Self {
            decimals: self.decimals.or(base.decimals),
            prefix: self.prefix.clone().or_else(|| base.prefix.clone()),
            suffix: self.suffix.clone().or_else(|| base.suffix.clone()),
            separator: self.separator.clone().or_else(|| base.separator.clone()),
            signed: self.signed.or(base.signed),
            compact: self.compact.or(base.compact),
        }
    }

    pub fn valid(&self) -> bool {
        self.decimals.is_none_or(|n| n <= 10)
    }

    pub fn write(&self, value: f64) -> String {
        let mut n = value.abs();
        let mut unit = "";
        if self.compact == Some(true) {
            for next in ["K", "M", "B", "T"] {
                if n < 1000.0 { break; }
                n /= 1000.0;
                unit = next;
            }
        }
        let digits = match self.decimals {
            Some(d) => format!("{n:.precision$}", precision = d as usize),
            None if !unit.is_empty() => format!("{n:.2e}").parse::<f64>().unwrap_or(n).to_string(),
            None => rounded(n).to_string(),
        };
        let mut out = String::new();
        if digits.bytes().any(|digit| digit > b'0') {
            if value < 0.0 { out.push('-'); }
            else if self.signed == Some(true) { out.push('+'); }
        }
        out.push_str(self.prefix.as_deref().unwrap_or(""));
        let whole = digits.find('.').unwrap_or(digits.len());
        for (i, c) in digits.char_indices() {
            if i > 0 && i < whole && (whole - i).is_multiple_of(3) {
                out.push_str(self.separator.as_deref().unwrap_or(","));
            }
            out.push(c);
        }
        out.push_str(unit);
        out.push_str(self.suffix.as_deref().unwrap_or(""));
        out
    }
}

pub(crate) fn rounded(value: f64) -> f64 {
    if value.abs() < 1e5 { format!("{value:.5e}").parse().unwrap_or(value) } else { value.round() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_grouping_and_units() {
        assert_eq!(Format::default().write(1234567.8), "1,234,568");
        let money = Format { decimals: Some(2), prefix: Some("$".into()), ..Format::default() };
        assert_eq!(money.write(-1204.5), "-$1,204.50");
        assert_eq!(money.write(-0.001), "$0.00");
        let short = Format { compact: Some(true), signed: Some(true), suffix: Some("%".into()), ..Format::default() };
        assert_eq!(short.write(1234567.0), "+1.23M%");
    }
}
