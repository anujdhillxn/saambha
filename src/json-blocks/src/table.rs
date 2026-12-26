use serde::{Deserialize, Serialize};
use serde_json::Number;
use crate::Format;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged, deny_unknown_fields)]
pub enum Column {
    Heading(String),
    Named {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<Format>,
        #[serde(default)]
        flash: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged, deny_unknown_fields)]
pub enum TableCell {
    Text(String),
    Number(Number),
    Empty,
    Formatted {
        #[serde(deserialize_with = "Deserialize::deserialize")]
        value: Option<Number>,
        format: Format,
    },
}

impl Column {
    pub fn name(&self) -> &str {
        match self { Self::Heading(s) | Self::Named { name: s, .. } => s }
    }

    pub fn format(&self) -> Option<&Format> {
        match self { Self::Named { format, .. } => format.as_ref(), _ => None }
    }

    pub(crate) fn valid(&self) -> bool {
        match self.format() {
            Some(format) => format.valid(),
            None => !matches!(self, Self::Named { flash: true, .. }),
        }
    }

    pub(crate) fn accepts(&self, cell: &TableCell) -> bool {
        match cell {
            TableCell::Text(_) => self.format().is_none(),
            TableCell::Formatted { format, .. } => self.format().is_some() && format.valid(),
            _ => self.format().is_some(),
        }
    }

    fn number(&self, cell: &TableCell) -> Option<(f64, Format)> {
        let base = self.format()?;
        match cell {
            TableCell::Number(n) => Some((n.as_f64()?, base.clone())),
            TableCell::Formatted { value: Some(n), format } => Some((n.as_f64()?, format.over(base))),
            _ => None,
        }
    }

    pub fn write(&self, cell: &TableCell) -> String {
        if let TableCell::Text(s) = cell { return s.clone(); }
        self.number(cell).map_or_else(|| "–".into(), |(n, format)| format.write(n))
    }

    pub fn change(&self, before: &TableCell, after: &TableCell) -> Option<std::cmp::Ordering> {
        if !matches!(self, Self::Named { flash: true, .. }) { return None; }
        let (a, old) = self.number(before)?;
        let (b, new) = self.number(after)?;
        if old != new { return None; }
        b.partial_cmp(&a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn changes_compare_raw_values_in_the_same_format() {
        let col: Column = serde_json::from_value(json!({"name":"Price","format":{"decimals":0},"flash":true})).unwrap();
        let a = TableCell::Number(1.into());
        let b = serde_json::from_value(json!({"value":1.1,"format":{"decimals":0}})).unwrap();
        let c = serde_json::from_value(json!({"value":2,"format":{"signed":true}})).unwrap();
        assert_eq!(col.write(&a), col.write(&b));
        assert_eq!(col.change(&a, &b), Some(std::cmp::Ordering::Greater));
        assert_eq!(col.change(&b, &a), Some(std::cmp::Ordering::Less));
        assert_eq!(col.change(&b, &c), None);
        assert_eq!(col.change(&a, &TableCell::Empty), None);
        assert!(serde_json::from_value::<TableCell>(json!({"format":{}})).is_err());
    }
}
