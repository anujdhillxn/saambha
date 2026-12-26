//! A chart: what's valid in one, what it says in words, and where things go in it, for a renderer to draw.

use serde::{Deserialize, Serialize};

/// Each of [series] over the [labels], which run along the horizontal axis.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Chart {
    #[serde(default)]
    pub kind: ChartKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// Written right after each value.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unit: String,
    pub labels: Vec<String>,
    pub series: Vec<Series>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ChartKind {
    #[default]
    Line,
    /// Side by side for each label.
    Bar,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Series {
    pub name: String,
    /// One for each label: None is a gap.
    pub values: Vec<Option<f64>>,
}

/// Round numbers that a chart's values lie between.
#[derive(Clone, Debug, PartialEq)]
pub struct Scale {
    /// From the lowest up, evenly spaced.
    pub ticks: Vec<f64>,
    decimals: usize,
}

/// Values this near each other, for their size, are the same on a scale.
const FLAT: f64 = 1e-12;
/// Values this near zero are zero on a scale.
const TINY: f64 = 1e-100;
/// How far off a round number is still on it, in steps.
const OFF: f64 = 1e-9;

impl Chart {
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.series.is_empty() {
            return Err("a chart has no series".into());
        }
        for Series { name, values } in &self.series {
            if name.trim().is_empty() {
                return Err("a series of a chart has an empty \"name\"".into());
            }
            if values.len() != self.labels.len() {
                return Err(format!("the series {name:?} of a chart has {} values, but there are {} labels", values.len(), self.labels.len()));
            }
        }
        Ok(())
    }

    /// Its latest, lowest and highest values, in words.
    pub fn description(&self) -> String {
        self.series.iter().map(|Series { name, values }| {
            let mut given = values.iter().flatten().copied();
            let Some(first) = given.next() else { return format!("{name}: no data") };
            let (latest, low, high) = given.fold((first, first, first), |(_, low, high), value| (value, low.min(value), high.max(value)));
            format!("{name}: latest {}, low {}, high {}", self.value(latest), self.value(low), self.value(high))
        }).collect::<Vec<_>>().join("; ")
    }

    /// [value] as it's written, with the unit: to 6 significant digits, but its whole part in full.
    pub fn value(&self, value: f64) -> String {
        let rounded = if value.abs() < 1e5 { format!("{value:.5e}").parse().unwrap_or(value) } else { value.round() };
        // Adding zero takes the sign off a negative one.
        format!("{}{}", rounded + 0.0, self.unit)
    }

    /// The scale its values are on, of about [most] steps at most, if it has any.
    pub fn scale(&self, most: usize) -> Option<Scale> {
        let given = || self.series.iter().flat_map(|series| &series.values).flatten().copied();
        let (low, high) = (given().reduce(f64::min)?, given().reduce(f64::max)?);
        Some(match self.kind {
            ChartKind::Line => Scale::new(low, high, most),
            ChartKind::Bar => Scale::new(low.min(0.0), high.max(0.0), most),
        })
    }

    /// How far along the axis the middle of the label [index] is, from 0 to 1.
    pub fn along(&self, index: usize) -> f64 {
        let count = self.labels.len() as f64;
        match self.kind {
            ChartKind::Line if self.labels.len() > 1 => index as f64 / (count - 1.0),
            _ => (index as f64 + 0.5) / count,
        }
    }

    /// The label nearest to [along] the axis, if there are any.
    pub fn nearest(&self, along: f64) -> Option<usize> {
        let last = self.labels.len().checked_sub(1)?;
        let index = match self.kind {
            ChartKind::Line => (along * last as f64).round(),
            ChartKind::Bar => (along * self.labels.len() as f64).floor(),
        };
        Some((index.max(0.0) as usize).min(last))
    }
}

impl Scale {
    fn new(low: f64, high: f64, most: usize) -> Scale {
        let size = low.abs().max(high.abs());
        let (low, high) = if size < TINY {
            (0.0, 1.0)
        } else if high / size - low / size < FLAT {
            ((low - size / 10.0).max(f64::MIN), (high + size / 10.0).min(f64::MAX))
        } else {
            (low, high)
        };
        let most = most.max(1) as f64;
        let least = high / most - low / most;
        let mut power = least.log10().floor() as i32;
        let round = [1.0, 2.0, 5.0].into_iter().find(|round| least <= round * 10f64.powi(power) * (1.0 + OFF)).unwrap_or_else(|| {
            power += 1;
            1.0
        });
        let step = round * 10f64.powi(power);
        let (from, to) = ((low / step + OFF).floor(), (high / step - OFF).ceil());
        let ticks = (0..=(to - from) as usize).map(|i| ((from + i as f64) * step + 0.0).clamp(f64::MIN, f64::MAX)).collect();
        Scale { ticks, decimals: usize::try_from(-power).unwrap_or_default() }
    }

    /// How far up it [value] is, from 0 to 1.
    pub fn up(&self, value: f64) -> f64 {
        let (low, high) = (self.ticks[0], self.ticks[self.ticks.len() - 1]);
        // Halved, as the whole of it can be more than a number holds.
        (value / 2.0 - low / 2.0) / (high / 2.0 - low / 2.0)
    }

    /// [tick] with as many decimals as they all need.
    pub fn text(&self, tick: f64) -> String {
        format!("{tick:.*}", self.decimals)
    }
}

/// Which labels to show along an axis, [middles] being where each one's is and [extent] where one starts and
/// ends: the first and the last if there's room for both, and as many between as leave [gap] between any two.
pub fn labels_shown(middles: &[f64], extent: impl Fn(usize) -> (f64, f64), gap: f64) -> Vec<usize> {
    let Some(last) = middles.len().checked_sub(1) else { return Vec::new() };
    let (mut shown, mut from) = (vec![0], extent(0).1 + gap);
    let to = extent(last).0;
    if last == 0 || from > to {
        return shown;
    }
    loop {
        // The one that ends first leaves the most room for the rest.
        let mut next: Option<(usize, f64)> = None;
        for (index, middle) in middles.iter().enumerate().take(last).skip(shown[shown.len() - 1] + 1) {
            if next.is_some_and(|(_, end)| *middle >= end) {
                break;
            }
            if *middle < from {
                continue;
            }
            let (start, end) = extent(index);
            if start >= from && end + gap <= to && next.is_none_or(|(_, first)| end < first) {
                next = Some((index, end));
            }
        }
        let Some((index, end)) = next else { break };
        shown.push(index);
        from = end + gap;
    }
    shown.push(last);
    shown
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::saved::as_text;
    use crate::testing::kept;

    fn chart(kind: ChartKind, series: &[&[Option<f64>]]) -> Chart {
        let series: Vec<_> = series.iter().enumerate().map(|(i, values)| Series { name: format!("s{i}"), values: values.to_vec() }).collect();
        Chart { kind, labels: (0..series[0].values.len()).map(|i| i.to_string()).collect(), series, ..Chart::default() }
    }

    // COMP-16
    #[test]
    fn a_chart_needs_series_as_long_as_its_labels() {
        let series = json!([{"name": "CPU", "values": [1, null, 2.5]}]);
        for rest in [json!({}), json!({"kind": "line"}), json!({"kind": "bar", "title": "Load", "unit": "%"})] {
            let mut chart = json!({"type": "chart", "labels": ["a", "b", "c"], "series": series});
            chart.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
            for written in [chart.clone(), json!({"type": "stack", "children": [chart]}), json!({"type": "card", "title": "T", "children": [chart]}),
                            json!({"type": "grid", "children": [chart]}), json!({"type": "list", "items": [chart]}),
                            json!([{"children": [{"id": "c", "type": "chart"}]}, {"id": "c", "labels": ["a", "b", "c"], "series": series}])] {
                assert!(kept(&written.to_string()).is_ok(), "{written}: {:?}", kept(&written.to_string()));
            }
        }
        for (chart, why) in [
            (json!({"type": "chart", "labels": [], "series": []}), "no series"), (json!({"type": "chart", "labels": []}), "missing field `series`"),
            (json!({"type": "chart", "series": series}), "missing field `labels`"), (json!({"type": "chart", "kind": "pie", "labels": ["a", "b", "c"], "series": series}), "unknown variant `pie`"),
            (json!({"type": "chart", "labels": ["a"], "series": series}), "\"CPU\" of a chart has 3 values, but there are 1 labels"),
            (json!({"type": "chart", "labels": [], "series": [{"name": " ", "values": []}]}), "empty \"name\""),
            (json!({"type": "chart", "labels": ["a"], "series": [{"name": "x", "values": ["1"]}]}), "invalid type"),
            (json!({"type": "chart", "labels": [], "series": [{"name": "x", "values": [], "tone": "good"}]}), "unknown field `tone`"),
        ] {
            let refused = kept(&chart.to_string()).expect_err(&chart.to_string());
            assert!(refused.contains(why), "{chart}: {refused}");
        }
    }

    // COMP-18
    #[test]
    fn it_says_each_series_latest_lowest_and_highest() {
        let chart = json!({"type": "chart", "title": "Load", "unit": "%", "labels": ["a", "b", "c", "d"],
            "series": [{"name": "CPU", "values": [40, 12.5, 60, null]}, {"name": "GPU", "values": [null, null, null, null]}, {"name": "Fan", "values": [null, -3, null, null]}]});
        assert_eq!(as_text(&kept(&chart.to_string()).unwrap()), "Load\nCPU: latest 60%, low 12.5%, high 60%; GPU: no data; Fan: latest -3%, low -3%, high -3%");
        assert_eq!(chart_of(&[Some(1.0), Some(2.0)]).description(), "s0: latest 2, low 1, high 2");
    }

    // COMP-16, COMP-18
    #[test]
    fn values_are_written_to_six_significant_digits() {
        let chart = Chart { unit: " ms".into(), ..chart_of(&[Some(199.78531604377298), Some(1234567.8)]) };
        assert_eq!(chart.description(), "s0: latest 1234568 ms, low 199.785 ms, high 1234568 ms");
        for (value, written) in [
            (199.785316, "199.785"), (1234567.8, "1234568"), (-1234567.8, "-1234568"), (99999.96, "100000"), (123456.4, "123456"), (12345.67, "12345.7"),
            (0.1 + 0.2, "0.3"), (0.000123456789, "0.000123457"), (2.50, "2.5"), (100.0, "100"), (123456789012.0, "123456789012"), (0.0, "0"), (-0.0, "0"),
        ] {
            assert_eq!(chart.value(value), format!("{written} ms"));
        }
    }

    fn chart_of(values: &[Option<f64>]) -> Chart {
        chart(ChartKind::Line, &[values])
    }

    // COMP-17
    #[test]
    fn a_scale_is_round_numbers_around_the_values() {
        let texts = |kind, low: f64, high: f64| {
            let scale = chart(kind, &[&[Some(low), None], &[None, Some(high)]]).scale(4).unwrap();
            scale.ticks.iter().map(|tick| scale.text(*tick)).collect::<Vec<_>>().join(" ")
        };
        for (low, high, line, bar) in [
            (12.0, 88.0, "0 20 40 60 80 100", "0 50 100"), (101.0, 103.5, "101 102 103 104", "0 50 100 150"), (0.1, 0.3, "0.10 0.15 0.20 0.25 0.30", "0.0 0.1 0.2 0.3"),
            (-5.0, 5.0, "-5 0 5", "-5 0 5"), (-30.0, -10.0, "-30 -25 -20 -15 -10", "-30 -20 -10 0"), (0.0, 0.0, "0.0 0.5 1.0", "0.0 0.5 1.0"), (5.0, 5.0, "4.5 5.0 5.5", "0 2 4 6"),
        ] {
            assert_eq!((texts(ChartKind::Line, low, high).as_str(), texts(ChartKind::Bar, low, high).as_str()), (line, bar), "{low} to {high}");
        }
        assert_eq!(chart_of(&[None, None]).scale(4), None);
        assert_eq!(chart_of(&[]).scale(4), None);
    }

    #[test]
    fn a_scale_holds_any_values() {
        for (low, high) in [(f64::MIN, f64::MAX), (f64::MAX, f64::MAX), (5e-324, 1e-320), (1e15, 1e15 + 0.25), (-1e-7, 1e300), (1.0, 1.0 + 1e-11)] {
            let scale = chart_of(&[Some(low), Some(high)]).scale(4).unwrap();
            assert!((2..8).contains(&scale.ticks.len()) && scale.ticks.iter().all(|tick| tick.is_finite()), "{low} to {high}: {scale:?}");
            assert!([low, high].iter().all(|value| (-0.01..=1.01).contains(&scale.up(*value))), "{low} to {high}: {scale:?}");
        }
    }

    // COMP-17
    #[test]
    fn the_nearest_label_is_found_where_each_is_drawn() {
        for (kind, places) in [(ChartKind::Line, [0.0, 0.5, 1.0]), (ChartKind::Bar, [1.0 / 6.0, 0.5, 5.0 / 6.0])] {
            let chart = chart(kind, &[&[None; 3]]);
            for (index, along) in places.into_iter().enumerate() {
                assert!((chart.along(index) - along).abs() < 1e-9);
                assert_eq!((chart.nearest(along - 0.1), chart.nearest(along + 0.1)), (Some(index), Some(index)), "{kind:?}");
            }
            assert_eq!((chart.nearest(-3.0), chart.nearest(3.0)), (Some(0), Some(2)));
        }
        assert_eq!(chart_of(&[None]).along(0), 0.5);
        assert_eq!(chart_of(&[]).nearest(0.5), None);
    }

    // COMP-17
    #[test]
    fn as_many_labels_show_as_fit_with_the_first_and_last() {
        // Each a width, centred 10 apart.
        let shown = |widths: &[f64]| {
            let middles: Vec<f64> = (0..widths.len()).map(|i| 10.0 * i as f64).collect();
            labels_shown(&middles, |i| (middles[i] - widths[i] / 2.0, middles[i] + widths[i] / 2.0), 2.0)
        };
        assert_eq!(shown(&[8.0; 5]), [0, 1, 2, 3, 4]);
        assert_eq!(shown(&[9.0; 5]), [0, 2, 4]);
        assert_eq!(shown(&[9.0; 6]), [0, 2, 5], "the last one's always there");
        assert_eq!(shown(&[4.0, 4.0, 30.0, 4.0, 4.0, 4.0]), [0, 1, 3, 4, 5], "a long one gives way to more");
        assert_eq!(shown(&[4.0, 4.0, 34.0]), [0], "no room for both");
        assert_eq!((shown(&[4.0]), shown(&[])), (vec![0], vec![]));
    }
}
