use std::collections::HashSet;

use serde::{Deserialize, Serialize};

const SVG_WIDTH: f64 = 1_090.0;
const SVG_HEIGHT: f64 = 556.0;
const PAD_LEFT: f64 = 68.0;
const PAD_TOP: f64 = 92.0;
const PLOT_WIDTH: f64 = 766.0;
const PLOT_HEIGHT: f64 = 388.0;
const RAIL_X: f64 = PAD_LEFT + PLOT_WIDTH + 20.0;
const RAIL_WIDTH: f64 = 222.0;

/// Selectable Y-axis quality metric for the Weight-vs-Accuracy Pareto benchmark chart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChartYMetric {
    #[default]
    Accuracy,
    ZeroEdit,
    Verbatim,
}

impl ChartYMetric {
    /// Chinese + technical axis title matching VoxFlow's Pareto benchmark design.
    pub const fn axis_title(self) -> &'static str {
        match self {
            Self::Accuracy => "端到端上屏准确率 100% - MER% (%)",
            Self::ZeroEdit => "整句零修改率 Zero-Edit Rate (%)",
            Self::Verbatim => "纯声学逐字准确率 100% - Verbatim MER% (%)",
        }
    }
}

/// Raw local pipeline aggregate before layout computation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChartLocalSeed {
    pub id: String,
    pub label: String,
    pub weight_bytes: u64,
    pub p50_latency_ms: f64,
    pub accuracy_pct: f64,
    pub zero_edit_pct: f64,
    pub verbatim_accuracy_pct: f64,
}

/// Raw Magpie cloud reference aggregate before layout computation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChartCloudSeed {
    pub id: String,
    pub label: String,
    pub p50_latency_ms: f64,
    pub accuracy_pct: f64,
    pub zero_edit_pct: f64,
    pub verbatim_accuracy_pct: f64,
}

/// Positioned local open-weight pipeline vertex on the log10 Weight-vs-Accuracy scatter plot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChartLocalPoint {
    pub id: String,
    pub label: String,
    pub weight_bytes: u64,
    pub weight_mb: f64,
    pub p50_latency_ms: f64,
    pub accuracy_pct: f64,
    pub zero_edit_pct: f64,
    pub verbatim_accuracy_pct: f64,
    pub is_pareto_accuracy: bool,
    pub is_pareto_zero_edit: bool,
    pub is_pareto_verbatim: bool,
    pub plot_x: f64,
    pub plot_y: f64,
    pub label_x: f64,
    pub label_y: f64,
    pub anchor_end: bool,
}

impl ChartLocalPoint {
    /// Returns the selected Y-axis quality value (`0.0..=100.0`).
    pub const fn metric_value(&self, metric: ChartYMetric) -> f64 {
        match metric {
            ChartYMetric::Accuracy => self.accuracy_pct,
            ChartYMetric::ZeroEdit => self.zero_edit_pct,
            ChartYMetric::Verbatim => self.verbatim_accuracy_pct,
        }
    }

    /// Returns `true` when this local pipeline lies on the monotonic Pareto frontier for `metric`.
    pub const fn is_pareto_for(&self, metric: ChartYMetric) -> bool {
        match metric {
            ChartYMetric::Accuracy => self.is_pareto_accuracy,
            ChartYMetric::ZeroEdit => self.is_pareto_zero_edit,
            ChartYMetric::Verbatim => self.is_pareto_verbatim,
        }
    }
}

/// Positioned remote/closed-weight model entry on the right-hand Magpie Cloud Reference Rail.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChartCloudRef {
    pub id: String,
    pub label: String,
    pub p50_latency_ms: f64,
    pub accuracy_pct: f64,
    pub zero_edit_pct: f64,
    pub verbatim_accuracy_pct: f64,
    pub plot_y: f64,
    pub label_y: f64,
}

impl ChartCloudRef {
    /// Returns the selected Y-axis quality value (`0.0..=100.0`).
    pub const fn metric_value(&self, metric: ChartYMetric) -> f64 {
        match metric {
            ChartYMetric::Accuracy => self.accuracy_pct,
            ChartYMetric::ZeroEdit => self.zero_edit_pct,
            ChartYMetric::Verbatim => self.verbatim_accuracy_pct,
        }
    }
}

/// Pre-computed Pareto benchmark chart model shared across SVG, interactive HTML, SwiftUI, and GTK.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParetoBenchmarkChart {
    pub title: String,
    pub subtitle: String,
    pub clip_count: usize,
    pub local_points: Vec<ChartLocalPoint>,
    pub cloud_refs: Vec<ChartCloudRef>,
    pub pareto_accuracy_ids: Vec<String>,
    pub pareto_zero_edit_ids: Vec<String>,
    pub pareto_verbatim_ids: Vec<String>,
}

fn compute_pareto_ids(seeds: &[ChartLocalSeed], extract: fn(&ChartLocalSeed) -> f64) -> Vec<String> {
    let mut indexed: Vec<&ChartLocalSeed> = seeds.iter().collect();
    indexed.sort_by(|a, b| {
        a.weight_bytes
            .cmp(&b.weight_bytes)
            .then_with(|| extract(b).total_cmp(&extract(a)))
            .then_with(|| a.p50_latency_ms.total_cmp(&b.p50_latency_ms))
    });

    let mut frontier = Vec::new();
    let mut best = f64::NEG_INFINITY;
    for item in indexed {
        let val = extract(item);
        if val > best + 1.0e-9 {
            frontier.push(item.id.clone());
            best = val;
        }
    }
    frontier
}

fn compute_x_bounds_mb(local_mb: &[f64]) -> (f64, f64) {
    let mut min_mb = 160.0_f64;
    let mut max_mb = 8_192.0_f64;
    for &mb in local_mb {
        let safe = mb.max(1.0);
        if safe < min_mb {
            min_mb = (safe * 0.8).max(1.0);
        }
        if safe > max_mb {
            max_mb = safe * 1.15;
        }
    }
    (min_mb, max_mb)
}

fn compute_y_bounds(values: &[f64]) -> (f64, f64) {
    if values.is_empty() {
        return (80.0, 100.0);
    }
    let mut min_v = f64::INFINITY;
    let mut max_v = f64::NEG_INFINITY;
    for &v in values {
        if v.is_finite() {
            min_v = min_v.min(v);
            max_v = max_v.max(v);
        }
    }
    if !min_v.is_finite() || !max_v.is_finite() {
        return (80.0, 100.0);
    }
    let low = (min_v - 2.0).floor().clamp(0.0, 95.0);
    let high = (max_v + 1.0).ceil().clamp((low + 5.0).min(100.0), 100.0);
    let adjusted_low = if high - low < 4.0 {
        (high - 5.0).max(0.0)
    } else {
        low
    };
    (adjusted_low, high)
}

fn x_of_mb(mb: f64, min_mb: f64, max_mb: f64) -> f64 {
    let min_log = min_mb.max(1.0).log10();
    let max_log = max_mb.max(min_mb + 1.0).log10();
    let cur_log = mb.max(1.0).log10();
    let frac = ((cur_log - min_log) / (max_log - min_log)).clamp(0.0, 1.0);
    PAD_LEFT + frac * PLOT_WIDTH
}

fn y_of_pct(val: f64, min_y: f64, max_y: f64) -> f64 {
    let span = (max_y - min_y).max(1.0e-6);
    let frac = ((val - min_y) / span).clamp(0.0, 1.0);
    PAD_TOP + PLOT_HEIGHT - frac * PLOT_HEIGHT
}

fn deoverlap_positions(targets: &[(usize, f64)], min_gap: f64, min_y: f64, max_y: f64) -> Vec<(usize, f64)> {
    if targets.is_empty() {
        return Vec::new();
    }
    let mut sorted: Vec<(usize, f64)> = targets
        .iter()
        .map(|&(idx, ty)| (idx, ty.clamp(min_y, max_y)))
        .collect();
    sorted.sort_by(|a, b| a.1.total_cmp(&b.1));

    for i in 1..sorted.len() {
        if sorted[i].1 - sorted[i - 1].1 < min_gap {
            sorted[i].1 = sorted[i - 1].1 + min_gap;
        }
    }
    if let Some(last) = sorted.last_mut() {
        if last.1 > max_y {
            last.1 = max_y;
        }
    }
    for i in (0..sorted.len().saturating_sub(1)).rev() {
        if sorted[i + 1].1 - sorted[i].1 < min_gap {
            sorted[i].1 = (sorted[i + 1].1 - min_gap).max(min_y);
        }
    }
    sorted
}

/// Builds a [`ParetoBenchmarkChart`] with pre-computed Pareto frontiers and de-overlapped label coordinates.
pub fn build_pareto_chart(
    title: impl Into<String>,
    subtitle: impl Into<String>,
    clip_count: usize,
    mut local_seeds: Vec<ChartLocalSeed>,
    cloud_seeds: Vec<ChartCloudSeed>,
) -> ParetoBenchmarkChart {
    local_seeds.sort_by(|a, b| {
        a.weight_bytes
            .cmp(&b.weight_bytes)
            .then_with(|| b.accuracy_pct.total_cmp(&a.accuracy_pct))
    });

    let pareto_accuracy_ids = compute_pareto_ids(&local_seeds, |s| s.accuracy_pct);
    let pareto_zero_edit_ids = compute_pareto_ids(&local_seeds, |s| s.zero_edit_pct);
    let pareto_verbatim_ids = compute_pareto_ids(&local_seeds, |s| s.verbatim_accuracy_pct);

    let set_acc: HashSet<&str> = pareto_accuracy_ids.iter().map(String::as_str).collect();
    let set_zero: HashSet<&str> = pareto_zero_edit_ids.iter().map(String::as_str).collect();
    let set_verb: HashSet<&str> = pareto_verbatim_ids.iter().map(String::as_str).collect();

    let local_mbs: Vec<f64> = local_seeds
        .iter()
        .map(|s| (s.weight_bytes as f64) / (1_024.0 * 1_024.0))
        .collect();
    let (min_mb, max_mb) = compute_x_bounds_mb(&local_mbs);

    let mut all_acc_vals: Vec<f64> = local_seeds.iter().map(|s| s.accuracy_pct).collect();
    all_acc_vals.extend(cloud_seeds.iter().map(|c| c.accuracy_pct));
    let (min_y, max_y) = compute_y_bounds(&all_acc_vals);

    let split_x = PAD_LEFT + PLOT_WIDTH * 0.45;
    let mut local_points = Vec::with_capacity(local_seeds.len());
    let mut left_targets = Vec::new();
    let mut right_targets = Vec::new();

    for (idx, seed) in local_seeds.into_iter().enumerate() {
        let weight_mb = (seed.weight_bytes as f64) / (1_024.0 * 1_024.0);
        let plot_x = x_of_mb(weight_mb, min_mb, max_mb);
        let plot_y = y_of_pct(seed.accuracy_pct, min_y, max_y);
        let is_pareto_accuracy = set_acc.contains(seed.id.as_str());
        let is_pareto_zero_edit = set_zero.contains(seed.id.as_str());
        let is_pareto_verbatim = set_verb.contains(seed.id.as_str());
        let anchor_end = plot_x > split_x;
        let label_x = if anchor_end { plot_x - 14.0 } else { plot_x + 12.0 };
        let target_y = if is_pareto_accuracy {
            plot_y - 10.0
        } else {
            plot_y + 14.0
        };
        if anchor_end {
            right_targets.push((idx, target_y));
        } else {
            left_targets.push((idx, target_y));
        }

        local_points.push(ChartLocalPoint {
            id: seed.id,
            label: seed.label,
            weight_bytes: seed.weight_bytes,
            weight_mb,
            p50_latency_ms: seed.p50_latency_ms,
            accuracy_pct: seed.accuracy_pct,
            zero_edit_pct: seed.zero_edit_pct,
            verbatim_accuracy_pct: seed.verbatim_accuracy_pct,
            is_pareto_accuracy,
            is_pareto_zero_edit,
            is_pareto_verbatim,
            plot_x,
            plot_y,
            label_x,
            label_y: target_y,
            anchor_end,
        });
    }

    for (idx, ly) in deoverlap_positions(&left_targets, 20.0, PAD_TOP + 16.0, PAD_TOP + PLOT_HEIGHT - 10.0) {
        local_points[idx].label_y = ly;
    }
    for (idx, ly) in deoverlap_positions(&right_targets, 22.0, PAD_TOP + 16.0, PAD_TOP + PLOT_HEIGHT - 10.0) {
        local_points[idx].label_y = ly;
    }

    let mut cloud_refs = Vec::with_capacity(cloud_seeds.len());
    let mut cloud_targets = Vec::with_capacity(cloud_seeds.len());
    for (idx, c) in cloud_seeds.into_iter().enumerate() {
        let py = y_of_pct(c.accuracy_pct, min_y, max_y);
        cloud_targets.push((idx, py));
        cloud_refs.push(ChartCloudRef {
            id: c.id,
            label: c.label,
            p50_latency_ms: c.p50_latency_ms,
            accuracy_pct: c.accuracy_pct,
            zero_edit_pct: c.zero_edit_pct,
            verbatim_accuracy_pct: c.verbatim_accuracy_pct,
            plot_y: py,
            label_y: py,
        });
    }
    for (idx, ly) in deoverlap_positions(&cloud_targets, 18.0, PAD_TOP + 38.0, PAD_TOP + PLOT_HEIGHT - 12.0) {
        cloud_refs[idx].label_y = ly;
    }

    ParetoBenchmarkChart {
        title: title.into(),
        subtitle: subtitle.into(),
        clip_count,
        local_points,
        cloud_refs,
        pareto_accuracy_ids,
        pareto_zero_edit_ids,
        pareto_verbatim_ids,
    }
}

fn latency_tier_color(ms: f64) -> &'static str {
    if ms <= 120.0 {
        "hsl(8, 84%, 55%)"
    } else if ms <= 1_000.0 {
        "hsl(198, 78%, 44%)"
    } else {
        "hsl(38, 88%, 56%)"
    }
}

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    for c in raw.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

fn format_weight_human(mb: f64) -> String {
    if mb >= 1_024.0 {
        format!("{:.2} GiB", mb / 1_024.0)
    } else {
        format!("{:.0} MB", mb)
    }
}

/// Renders a standalone vector `.svg` Weight-vs-Accuracy Pareto benchmark chart for `metric`.
pub fn render_pareto_svg(chart: &ParetoBenchmarkChart, metric: ChartYMetric) -> String {
    let local_mbs: Vec<f64> = chart.local_points.iter().map(|p| p.weight_mb).collect();
    let (min_mb, max_mb) = compute_x_bounds_mb(&local_mbs);

    let mut metric_vals: Vec<f64> = chart
        .local_points
        .iter()
        .map(|p| p.metric_value(metric))
        .collect();
    metric_vals.extend(chart.cloud_refs.iter().map(|c| c.metric_value(metric)));
    let (min_y, max_y) = compute_y_bounds(&metric_vals);

    let mut svg = String::with_capacity(16_384);
    svg.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {SVG_WIDTH:.0} {SVG_HEIGHT:.0}\" width=\"{SVG_WIDTH:.0}\" height=\"{SVG_HEIGHT:.0}\" role=\"img\" aria-label=\"{}\" style=\"font-family: -apple-system, BlinkMacSystemFont, 'SF Pro Text', 'Inter', system-ui, sans-serif; font-variant-numeric: tabular-nums;\">\n",
        xml_escape(&chart.title)
    ));
    svg.push_str(&format!(
        "  <rect x=\"0\" y=\"0\" width=\"{SVG_WIDTH:.0}\" height=\"{SVG_HEIGHT:.0}\" rx=\"14\" fill=\"#0f1216\"/>\n"
    ));
    svg.push_str(&format!(
        "  <rect x=\"8\" y=\"8\" width=\"{:.0}\" height=\"{:.0}\" rx=\"12\" fill=\"#181d24\" stroke=\"rgba(255,255,255,0.11)\"/>\n",
        SVG_WIDTH - 16.0,
        SVG_HEIGHT - 16.0
    ));

    svg.push_str(&format!(
        "  <text x=\"28\" y=\"36\" fill=\"#eef2f6\" font-size=\"16\" font-weight=\"600\">{}</text>\n",
        xml_escape(&chart.title)
    ));
    svg.push_str(&format!(
        "  <text x=\"28\" y=\"56\" fill=\"#9aa5b4\" font-size=\"12\">{} · N={} clips</text>\n",
        xml_escape(&chart.subtitle),
        chart.clip_count
    ));

    svg.push_str("  <g transform=\"translate(28, 74)\" font-size=\"11\" fill=\"#9aa5b4\">\n");
    svg.push_str("    <circle cx=\"5\" cy=\"-4\" r=\"4.5\" fill=\"hsl(8, 84%, 55%)\"/><text x=\"14\" y=\"0\">P50 &lt;= 120 ms 即时上屏档</text>\n");
    svg.push_str("    <circle cx=\"175\" cy=\"-4\" r=\"4.5\" fill=\"hsl(198, 78%, 44%)\"/><text x=\"184\" y=\"0\">120..1000 ms 亚秒档</text>\n");
    svg.push_str("    <circle cx=\"320\" cy=\"-4\" r=\"4.5\" fill=\"hsl(38, 88%, 56%)\"/><text x=\"329\" y=\"0\">&gt; 1000 ms 离线重型档</text>\n");
    svg.push_str("    <line x1=\"465\" y1=\"-4\" x2=\"483\" y2=\"-4\" stroke=\"hsl(8, 84%, 55%)\" stroke-width=\"2.2\"/><text x=\"490\" y=\"0\">本地开源帕累托最优前沿阶梯线</text>\n");
    svg.push_str("    <line x1=\"675\" y1=\"-4\" x2=\"693\" y2=\"-4\" stroke=\"#8b9bb0\" stroke-width=\"1.6\" stroke-dasharray=\"5 4\"/><text x=\"700\" y=\"0\">Magpie 闭源云端水平参考线</text>\n");
    svg.push_str("  </g>\n");

    svg.push_str(&format!(
        "  <rect x=\"{RAIL_X:.1}\" y=\"{PAD_TOP:.1}\" width=\"{RAIL_WIDTH:.1}\" height=\"{PLOT_HEIGHT:.1}\" rx=\"8\" fill=\"rgba(255,255,255,0.03)\" stroke=\"rgba(255,255,255,0.09)\"/>\n"
    ));
    svg.push_str(&format!(
        "  <text x=\"{:.1}\" y=\"{:.1}\" fill=\"#9aa5b4\" font-size=\"11\" font-weight=\"600\">Magpie 闭源云端参考轨</text>\n",
        RAIL_X + 12.0,
        PAD_TOP + 20.0
    ));

    let y_steps = 5_usize;
    for i in 0..=y_steps {
        let val = min_y + ((max_y - min_y) * (i as f64)) / (y_steps as f64);
        let y = y_of_pct(val, min_y, max_y);
        svg.push_str(&format!(
            "  <line x1=\"{PAD_LEFT:.1}\" y1=\"{y:.1}\" x2=\"{:.1}\" y2=\"{y:.1}\" stroke=\"rgba(255,255,255,0.08)\" stroke-width=\"1\"/>\n",
            PAD_LEFT + PLOT_WIDTH
        ));
        svg.push_str(&format!(
            "  <text x=\"{:.1}\" y=\"{:.1}\" fill=\"#9aa5b4\" font-size=\"11\" text-anchor=\"end\">{val:.1}%</text>\n",
            PAD_LEFT - 10.0,
            y + 4.0
        ));
    }

    let x_ticks = [
        (64.0, "64 MB"),
        (200.0, "200 MB"),
        (512.0, "512 MB"),
        (1_024.0, "1 GiB"),
        (2_048.0, "2 GiB"),
        (4_096.0, "4 GiB"),
        (8_192.0, "8 GiB"),
    ];
    for &(tick_mb, tick_label) in &x_ticks {
        if tick_mb < min_mb || tick_mb > max_mb {
            continue;
        }
        let x = x_of_mb(tick_mb, min_mb, max_mb);
        svg.push_str(&format!(
            "  <line x1=\"{x:.1}\" y1=\"{PAD_TOP:.1}\" x2=\"{x:.1}\" y2=\"{:.1}\" stroke=\"rgba(255,255,255,0.06)\" stroke-width=\"1\"/>\n",
            PAD_TOP + PLOT_HEIGHT
        ));
        svg.push_str(&format!(
            "  <text x=\"{x:.1}\" y=\"{:.1}\" fill=\"#9aa5b4\" font-size=\"11\" text-anchor=\"middle\">{tick_label}</text>\n",
            PAD_TOP + PLOT_HEIGHT + 22.0
        ));
    }

    svg.push_str(&format!(
        "  <text x=\"{:.1}\" y=\"{:.1}\" fill=\"#eef2f6\" font-size=\"12\" font-weight=\"500\" text-anchor=\"middle\">本地模型量化权重总体积 Weight Size (ASR + 激活 SLM, log10 对数坐标)</text>\n",
        PAD_LEFT + PLOT_WIDTH * 0.5,
        PAD_TOP + PLOT_HEIGHT + 48.0
    ));
    let mid_y = PAD_TOP + PLOT_HEIGHT * 0.5;
    svg.push_str(&format!(
        "  <text x=\"18\" y=\"{mid_y:.1}\" fill=\"#eef2f6\" font-size=\"12\" font-weight=\"500\" text-anchor=\"middle\" transform=\"rotate(-90 18 {mid_y:.1})\">{}</text>\n",
        xml_escape(metric.axis_title())
    ));

    let cloud_ys: Vec<(usize, f64)> = chart
        .cloud_refs
        .iter()
        .enumerate()
        .map(|(i, c)| (i, y_of_pct(c.metric_value(metric), min_y, max_y)))
        .collect();
    let mut cloud_label_ys: Vec<f64> = cloud_ys.iter().map(|&(_, y)| y).collect();
    for (idx, ly) in deoverlap_positions(&cloud_ys, 18.0, PAD_TOP + 38.0, PAD_TOP + PLOT_HEIGHT - 12.0) {
        cloud_label_ys[idx] = ly;
    }

    for (idx, c) in chart.cloud_refs.iter().enumerate() {
        let val = c.metric_value(metric);
        let y = y_of_pct(val, min_y, max_y);
        let ly = cloud_label_ys[idx];
        svg.push_str(&format!(
            "  <line x1=\"{PAD_LEFT:.1}\" y1=\"{y:.1}\" x2=\"{:.1}\" y2=\"{y:.1}\" stroke=\"rgba(154,165,180,0.42)\" stroke-width=\"1.4\" stroke-dasharray=\"5 4\"/>\n",
            RAIL_X + 10.0
        ));
        svg.push_str(&format!(
            "  <circle cx=\"{:.1}\" cy=\"{y:.1}\" r=\"4\" fill=\"#9aa5b4\"/>\n",
            RAIL_X + 16.0
        ));
        if (ly - y).abs() > 2.0 {
            svg.push_str(&format!(
                "  <line x1=\"{:.1}\" y1=\"{y:.1}\" x2=\"{:.1}\" y2=\"{ly:.1}\" stroke=\"rgba(154,165,180,0.4)\" stroke-width=\"1\"/>\n",
                RAIL_X + 20.0,
                RAIL_X + 26.0
            ));
        }
        svg.push_str(&format!(
            "  <text x=\"{:.1}\" y=\"{:.1}\" fill=\"#d5dde7\" font-size=\"11\">{} {val:.1}%</text>\n",
            RAIL_X + 28.0,
            ly + 4.0,
            xml_escape(&c.label)
        ));
    }

    let mut pareto_pts: Vec<&ChartLocalPoint> = chart
        .local_points
        .iter()
        .filter(|p| p.is_pareto_for(metric))
        .collect();
    pareto_pts.sort_by(|a, b| a.weight_bytes.cmp(&b.weight_bytes));

    if pareto_pts.len() > 1 {
        let p0x = x_of_mb(pareto_pts[0].weight_mb, min_mb, max_mb);
        let p0y = y_of_pct(pareto_pts[0].metric_value(metric), min_y, max_y);
        let mut d = format!("M {p0x:.1} {p0y:.1}");
        for i in 1..pareto_pts.len() {
            let px = x_of_mb(pareto_pts[i].weight_mb, min_mb, max_mb);
            let prev_y = y_of_pct(pareto_pts[i - 1].metric_value(metric), min_y, max_y);
            let py = y_of_pct(pareto_pts[i].metric_value(metric), min_y, max_y);
            d.push_str(&format!(" L {px:.1} {prev_y:.1} L {px:.1} {py:.1}"));
        }
        svg.push_str(&format!(
            "  <path d=\"{d}\" fill=\"none\" stroke=\"hsl(8, 84%, 55%)\" stroke-width=\"2.2\" stroke-opacity=\"0.85\"/>\n"
        ));
    }

    let split_x = PAD_LEFT + PLOT_WIDTH * 0.45;
    let mut left_targets = Vec::new();
    let mut right_targets = Vec::new();
    let mut point_coords = Vec::with_capacity(chart.local_points.len());
    for (idx, p) in chart.local_points.iter().enumerate() {
        let x = x_of_mb(p.weight_mb, min_mb, max_mb);
        let y = y_of_pct(p.metric_value(metric), min_y, max_y);
        let is_pareto = p.is_pareto_for(metric);
        let anchor_end = x > split_x;
        let target_y = if is_pareto { y - 10.0 } else { y + 14.0 };
        if anchor_end {
            right_targets.push((idx, target_y));
        } else {
            left_targets.push((idx, target_y));
        }
        point_coords.push((x, y, target_y, anchor_end, is_pareto));
    }
    for (idx, ly) in deoverlap_positions(&left_targets, 20.0, PAD_TOP + 16.0, PAD_TOP + PLOT_HEIGHT - 10.0) {
        point_coords[idx].2 = ly;
    }
    for (idx, ly) in deoverlap_positions(&right_targets, 22.0, PAD_TOP + 16.0, PAD_TOP + PLOT_HEIGHT - 10.0) {
        point_coords[idx].2 = ly;
    }

    for (idx, p) in chart.local_points.iter().enumerate() {
        let (x, y, ly, anchor_end, is_pareto) = point_coords[idx];
        let dx = if anchor_end { -14.0 } else { 12.0 };
        let anchor = if anchor_end { "end" } else { "start" };
        let color = latency_tier_color(p.p50_latency_ms);
        let val = p.metric_value(metric);

        let x1 = x + if dx > 0.0 { 6.0 } else { -6.0 };
        let x2 = x + dx + if dx > 0.0 { -2.0 } else { 2.0 };
        let leader_stroke = if is_pareto {
            "rgba(238,242,246,0.34)"
        } else {
            "rgba(154,165,180,0.24)"
        };
        svg.push_str(&format!(
            "  <g data-model-id=\"{}\">\n",
            xml_escape(&p.id)
        ));
        svg.push_str(&format!(
            "    <line x1=\"{x1:.1}\" y1=\"{y:.1}\" x2=\"{x2:.1}\" y2=\"{ly:.1}\" stroke=\"{leader_stroke}\" stroke-width=\"1\"/>\n"
        ));
        if is_pareto {
            svg.push_str(&format!(
                "    <circle cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"9.5\" fill=\"none\" stroke=\"{color}\" stroke-opacity=\"0.35\" stroke-width=\"2\"/>\n"
            ));
        }
        svg.push_str(&format!(
            "    <circle cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"{}\" fill=\"{color}\" opacity=\"{}\"/>\n",
            if is_pareto { "5.8" } else { "4.5" },
            if is_pareto { "1" } else { "0.55" }
        ));
        svg.push_str(&format!(
            "    <text x=\"{:.1}\" y=\"{:.1}\" fill=\"{}\" font-size=\"11\" font-weight=\"{}\" text-anchor=\"{anchor}\">{} ({val:.1}%, {:.0}ms)</text>\n",
            x + dx,
            ly + 4.0,
            if is_pareto { "#eef2f6" } else { "#9aa5b4" },
            if is_pareto { "600" } else { "400" },
            xml_escape(&p.label),
            p.p50_latency_ms
        ));
        svg.push_str("  </g>\n");
    }

    svg.push_str("</svg>\n");
    svg
}

/// Renders a zero-CDN self-contained interactive `.html` report embedding the 3-tab Y-axis metric switcher,
/// hover telemetry readout, and full `tabular-nums` per-model comparison table.
pub fn render_pareto_html(chart: &ParetoBenchmarkChart) -> String {
    let chart_json = serde_json::to_string(chart)
        .unwrap_or_else(|_| "{}".to_owned())
        .replace("</", "<\\/");

    let mut table_rows = String::new();
    for p in &chart.local_points {
        let status_badge = if p.is_pareto_accuracy {
            "<span class=\"badge pareto\">帕累托前沿顶点</span>"
        } else {
            "<span class=\"badge dom\">被前沿支配点</span>"
        };
        table_rows.push_str(&format!(
            "<tr><td>{}</td><td>{status_badge}</td><td class=\"num\">{}</td><td class=\"num\">{:.1} ms</td><td class=\"num\">{:.2}%</td><td class=\"num\">{:.2}%</td><td class=\"num\">{:.2}%</td></tr>\n",
            xml_escape(&p.label),
            format_weight_human(p.weight_mb),
            p.p50_latency_ms,
            p.accuracy_pct,
            p.zero_edit_pct,
            p.verbatim_accuracy_pct
        ));
    }
    for c in &chart.cloud_refs {
        table_rows.push_str(&format!(
            "<tr><td>{}</td><td><span class=\"badge cloud\">Magpie 闭源参考轨</span></td><td class=\"num\">Cloud Reference</td><td class=\"num\">{:.1} ms</td><td class=\"num\">{:.2}%</td><td class=\"num\">{:.2}%</td><td class=\"num\">{:.2}%</td></tr>\n",
            xml_escape(&c.label),
            c.p50_latency_ms,
            c.accuracy_pct,
            c.zero_edit_pct,
            c.verbatim_accuracy_pct
        ));
    }

    format!(
        r##"<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>{title}</title>
  <style>
    :root {{
      --bg: #0f1216;
      --panel: rgba(24, 29, 36, 0.94);
      --border: rgba(255, 255, 255, 0.11);
      --text: #eef2f6;
      --muted: #9aa5b4;
      --vermilion: hsl(8, 84%, 55%);
      --cerulean: hsl(198, 78%, 44%);
      --amber: hsl(38, 88%, 56%);
      --cloud: #8b9bb0;
      --vf-ease-out: cubic-bezier(0.23, 1, 0.32, 1);
    }}
    * {{ box-sizing: border-box; }}
    body {{
      margin: 0;
      padding: 20px 24px;
      background: var(--bg);
      color: var(--text);
      font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", "Inter", system-ui, sans-serif;
      font-variant-numeric: tabular-nums;
    }}
    .wrap {{
      max-width: 1152px;
      margin: 0 auto;
      background: var(--panel);
      border: 1px solid var(--border);
      border-radius: 14px;
      padding: 18px 22px 20px;
    }}
    .top {{
      display: flex;
      flex-wrap: wrap;
      justify-content: space-between;
      align-items: flex-start;
      gap: 14px;
      margin-bottom: 12px;
    }}
    h1 {{ margin: 0 0 4px; font-size: 17px; font-weight: 600; letter-spacing: -0.01em; }}
    .sub {{ margin: 0; font-size: 12.5px; color: var(--muted); }}
    .switcher {{
      display: inline-flex;
      background: rgba(255, 255, 255, 0.05);
      border: 1px solid var(--border);
      border-radius: 9px;
      padding: 3px;
      gap: 4px;
    }}
    .switcher button {{
      border: 0;
      background: transparent;
      color: var(--muted);
      font-size: 12px;
      font-weight: 500;
      padding: 6px 11px;
      border-radius: 6px;
      cursor: pointer;
      transition: background 160ms var(--vf-ease-out), color 160ms var(--vf-ease-out);
    }}
    .switcher button.active {{
      background: rgba(255, 255, 255, 0.14);
      color: var(--text);
    }}
    .legend {{
      display: flex;
      flex-wrap: wrap;
      gap: 16px;
      font-size: 12px;
      color: var(--muted);
      margin-bottom: 10px;
      padding-bottom: 10px;
      border-bottom: 1px solid var(--border);
    }}
    .legend span {{ display: inline-flex; align-items: center; gap: 6px; }}
    .dot {{ width: 9px; height: 9px; border-radius: 50%; display: inline-block; }}
    .line-swatch {{ width: 18px; height: 2px; display: inline-block; }}
    svg {{ width: 100%; height: auto; display: block; }}
    .foot {{
      margin-top: 10px;
      padding-top: 8px;
      border-top: 1px solid rgba(255, 255, 255, 0.07);
      font-size: 11.5px;
      color: var(--muted);
      display: flex;
      justify-content: space-between;
      flex-wrap: wrap;
      gap: 8px;
    }}
    table {{
      width: 100%;
      border-collapse: collapse;
      margin-top: 16px;
      font-size: 12px;
    }}
    th, td {{
      padding: 8px 10px;
      border-bottom: 1px solid rgba(255, 255, 255, 0.07);
      text-align: left;
    }}
    th {{ color: var(--muted); font-weight: 600; }}
    td.num, th.num {{ text-align: right; font-variant-numeric: tabular-nums; }}
    .badge {{
      display: inline-block;
      padding: 2px 7px;
      border-radius: 999px;
      font-size: 11px;
      font-weight: 500;
    }}
    .badge.pareto {{ background: rgba(235, 86, 52, 0.18); color: #ff8e75; }}
    .badge.dom {{ background: rgba(255, 255, 255, 0.06); color: var(--muted); }}
    .badge.cloud {{ background: rgba(25, 148, 200, 0.18); color: #7ad0f5; }}
  </style>
</head>
<body>
  <div class="wrap">
    <div class="top">
      <div>
        <h1>{title}</h1>
        <p class="sub">{subtitle} · N={clip_count} clips</p>
      </div>
      <div class="switcher" id="metricSwitcher">
        <button data-metric="accuracy" class="active">100% - MER% 上屏准确率</button>
        <button data-metric="zeroEdit">Zero-Edit 整句免改率</button>
        <button data-metric="verbatim">100% - Verbatim 逐字准确率</button>
      </div>
    </div>
    <div class="legend">
      <span><i class="dot" style="background: var(--vermilion)"></i> 松键延迟 &le; 120 ms 即时上屏档</span>
      <span><i class="dot" style="background: var(--cerulean)"></i> 松键延迟 120 至 1000 ms 亚秒档</span>
      <span><i class="dot" style="background: var(--amber)"></i> 松键延迟 &gt; 1000 ms 离线重型档</span>
      <span><i class="line-swatch" style="background: var(--vermilion)"></i> 本地开源帕累托最优前沿阶梯线</span>
      <span><i class="line-swatch" style="border-top: 2px dashed var(--cloud)"></i> Magpie 闭源云端水平参考线</span>
    </div>
    <svg id="chart" viewBox="0 0 1090 480" role="img" aria-label="{title}"></svg>
    <div class="foot">
      <span>Generated offline by voxflow-eval</span>
      <span id="hoverReadout">悬停数据点查看完整流水线配置与耗时</span>
    </div>
    <table>
      <thead>
        <tr>
          <th>Pipeline (ASR + Polish)</th>
          <th>Frontier Status</th>
          <th class="num">Weight Size</th>
          <th class="num">P50 Latency</th>
          <th class="num">100% - MER%</th>
          <th class="num">Zero-Edit %</th>
          <th class="num">100% - Verbatim%</th>
        </tr>
      </thead>
      <tbody>
        {table_rows}
      </tbody>
    </table>
  </div>
  <script>
    const CHART = {chart_json};
    const metricMeta = {{
      accuracy: {{ title: "端到端上屏准确率 100% - MER% (%)", field: "accuracy_pct", paretoIds: new Set(CHART.pareto_accuracy_ids || []) }},
      zeroEdit: {{ title: "整句零修改率 Zero-Edit Rate (%)", field: "zero_edit_pct", paretoIds: new Set(CHART.pareto_zero_edit_ids || []) }},
      verbatim: {{ title: "纯声学逐字准确率 100% - Verbatim MER% (%)", field: "verbatim_accuracy_pct", paretoIds: new Set(CHART.pareto_verbatim_ids || []) }}
    }};
    const svg = document.getElementById("chart");
    const readout = document.getElementById("hoverReadout");
    const NS = "http://www.w3.org/2000/svg";

    function el(tag, attrs = {{}}, text = null) {{
      const node = document.createElementNS(NS, tag);
      for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
      if (text !== null) node.textContent = text;
      return node;
    }}
    function tierColor(ms) {{
      if (ms <= 120) return "hsl(8, 84%, 55%)";
      if (ms <= 1000) return "hsl(198, 78%, 44%)";
      return "hsl(38, 88%, 56%)";
    }}
    function deoverlap(items, minGap, minY, maxY) {{
      const sorted = [...items].sort((a, b) => a.targetY - b.targetY);
      for (let i = 0; i < sorted.length; i++) {{
        sorted[i].labelY = Math.max(minY, Math.min(maxY, sorted[i].targetY));
        if (i > 0 && sorted[i].labelY - sorted[i - 1].labelY < minGap) {{
          sorted[i].labelY = sorted[i - 1].labelY + minGap;
        }}
      }}
      if (sorted.length > 0 && sorted[sorted.length - 1].labelY > maxY) {{
        sorted[sorted.length - 1].labelY = maxY;
        for (let i = sorted.length - 2; i >= 0; i--) {{
          if (sorted[i + 1].labelY - sorted[i].labelY < minGap) {{
            sorted[i].labelY = Math.max(minY, sorted[i + 1].labelY - minGap);
          }}
        }}
      }}
      return sorted;
    }}
    function computeYBounds(vals) {{
      if (!vals.length) return [80, 100];
      const lo = Math.max(0, Math.min(95, Math.floor(Math.min(...vals) - 2)));
      const hi = Math.min(100, Math.max(lo + 5, Math.ceil(Math.max(...vals) + 1)));
      return [hi - lo < 4 ? Math.max(0, hi - 5) : lo, hi];
    }}
    function computeXBounds(mbs) {{
      let lo = 160, hi = 8192;
      for (const raw of mbs) {{
        const mb = Math.max(1, raw);
        if (mb < lo) lo = Math.max(1, mb * 0.8);
        if (mb > hi) hi = mb * 1.15;
      }}
      return [lo, hi];
    }}
    function render(metricKey) {{
      svg.innerHTML = "";
      const meta = metricMeta[metricKey];
      const padL = 66, padT = 18, plotW = 768, plotH = 392;
      const railX = padL + plotW + 20, railW = 222;
      const localModels = CHART.local_points || [];
      const cloudRefs = CHART.cloud_refs || [];
      const [minMb, maxMb] = computeXBounds(localModels.map(m => m.weight_mb));
      const minLog = Math.log10(minMb), maxLog = Math.log10(maxMb);
      const allVals = [...localModels.map(m => m[meta.field]), ...cloudRefs.map(c => c[meta.field])];
      const [minY, maxY] = computeYBounds(allVals);

      const xOf = (mb) => padL + ((Math.log10(Math.max(1, mb)) - minLog) / (maxLog - minLog)) * plotW;
      const yOf = (val) => padT + plotH - ((val - minY) / Math.max(1e-6, maxY - minY)) * plotH;

      svg.appendChild(el("rect", {{
        x: railX, y: padT, width: railW, height: plotH, rx: 8,
        fill: "rgba(255,255,255,0.03)", stroke: "rgba(255,255,255,0.09)"
      }}));
      svg.appendChild(el("text", {{
        x: railX + 12, y: padT + 20, fill: "#9aa5b4", "font-size": "11", "font-weight": "600"
      }}, "Magpie 闭源云端参考轨"));

      for (let i = 0; i <= 5; i++) {{
        const val = minY + ((maxY - minY) * i) / 5;
        const y = yOf(val);
        svg.appendChild(el("line", {{
          x1: padL, y1: y, x2: padL + plotW, y2: y,
          stroke: "rgba(255,255,255,0.08)", "stroke-width": "1"
        }}));
        svg.appendChild(el("text", {{
          x: padL - 10, y: y + 4, fill: "#9aa5b4", "font-size": "11", "text-anchor": "end"
        }}, val.toFixed(1) + "%"));
      }}

      for (const t of [
        {{ mb: 64, label: "64 MB" }},
        {{ mb: 200, label: "200 MB" }},
        {{ mb: 512, label: "512 MB" }},
        {{ mb: 1024, label: "1 GiB" }},
        {{ mb: 2048, label: "2 GiB" }},
        {{ mb: 4096, label: "4 GiB" }},
        {{ mb: 8192, label: "8 GiB" }}
      ]) {{
        if (t.mb < minMb || t.mb > maxMb) continue;
        const x = xOf(t.mb);
        svg.appendChild(el("line", {{
          x1: x, y1: padT, x2: x, y2: padT + plotH,
          stroke: "rgba(255,255,255,0.06)", "stroke-width": "1"
        }}));
        svg.appendChild(el("text", {{
          x, y: padT + plotH + 22, fill: "#9aa5b4", "font-size": "11", "text-anchor": "middle"
        }}, t.label));
      }}

      svg.appendChild(el("text", {{
        x: padL + plotW / 2, y: padT + plotH + 48,
        fill: "#eef2f6", "font-size": "12", "font-weight": "500", "text-anchor": "middle"
      }}, "本地模型量化权重总体积 Weight Size (ASR + 激活 SLM, log10 对数坐标)"));
      svg.appendChild(el("text", {{
        x: 16, y: padT + plotH / 2,
        fill: "#eef2f6", "font-size": "12", "font-weight": "500", "text-anchor": "middle",
        transform: `rotate(-90 16 ${{padT + plotH / 2}})`
      }}, meta.title));

      const cloudItems = cloudRefs.map(c => ({{ ref: c, y: yOf(c[meta.field]), targetY: yOf(c[meta.field]) }}));
      deoverlap(cloudItems, 18, padT + 38, padT + plotH - 12);
      for (const item of cloudItems) {{
        svg.appendChild(el("line", {{
          x1: padL, y1: item.y, x2: railX + 10, y2: item.y,
          stroke: "rgba(154,165,180,0.42)", "stroke-width": "1.4", "stroke-dasharray": "5 4"
        }}));
        svg.appendChild(el("circle", {{ cx: railX + 16, cy: item.y, r: 4, fill: "#9aa5b4" }}));
        if (Math.abs(item.labelY - item.y) > 2) {{
          svg.appendChild(el("line", {{
            x1: railX + 20, y1: item.y, x2: railX + 26, y2: item.labelY,
            stroke: "rgba(154,165,180,0.4)", "stroke-width": "1"
          }}));
        }}
        svg.appendChild(el("text", {{
          x: railX + 28, y: item.labelY + 4, fill: "#d5dde7", "font-size": "11"
        }}, `${{item.ref.label}} ${{item.ref[meta.field].toFixed(1)}}%`));
      }}

      const sorted = [...localModels].sort((a, b) => a.weight_bytes - b.weight_bytes);
      const pareto = sorted.filter(m => meta.paretoIds.has(m.id));
      if (pareto.length > 1) {{
        let d = `M ${{xOf(pareto[0].weight_mb).toFixed(1)}} ${{yOf(pareto[0][meta.field]).toFixed(1)}}`;
        for (let i = 1; i < pareto.length; i++) {{
          const px = xOf(pareto[i].weight_mb).toFixed(1);
          const prevY = yOf(pareto[i - 1][meta.field]).toFixed(1);
          const py = yOf(pareto[i][meta.field]).toFixed(1);
          d += ` L ${{px}} ${{prevY}} L ${{px}} ${{py}}`;
        }}
        svg.appendChild(el("path", {{
          d, fill: "none", stroke: "hsl(8, 84%, 55%)", "stroke-width": "2.2", "stroke-opacity": "0.85"
        }}));
      }}

      const splitX = padL + plotW * 0.45;
      const leftItems = [], rightItems = [];
      for (const m of sorted) {{
        const x = xOf(m.weight_mb), y = yOf(m[meta.field]);
        const isPareto = meta.paretoIds.has(m.id);
        const entry = {{ m, x, y, isPareto, targetY: isPareto ? y - 10 : y + 14 }};
        if (x <= splitX) leftItems.push(entry);
        else rightItems.push(entry);
      }}
      deoverlap(leftItems, 20, padT + 16, padT + plotH - 10);
      deoverlap(rightItems, 22, padT + 16, padT + plotH - 10);

      for (const side of [
        {{ list: leftItems, anchor: "start", dx: 12 }},
        {{ list: rightItems, anchor: "end", dx: -14 }}
      ]) {{
        for (const item of side.list) {{
          const {{ m, x, y, isPareto, labelY }} = item;
          const g = el("g", {{ style: "cursor: pointer" }});
          g.appendChild(el("line", {{
            x1: x + (side.dx > 0 ? 6 : -6), y1: y,
            x2: x + side.dx + (side.dx > 0 ? -2 : 2), y2: labelY,
            stroke: isPareto ? "rgba(238,242,246,0.34)" : "rgba(154,165,180,0.24)",
            "stroke-width": "1"
          }}));
          if (isPareto) {{
            g.appendChild(el("circle", {{
              cx: x, cy: y, r: 9.5, fill: "none",
              stroke: tierColor(m.p50_latency_ms), "stroke-opacity": "0.35", "stroke-width": "2"
            }}));
          }}
          g.appendChild(el("circle", {{
            cx: x, cy: y, r: isPareto ? 5.8 : 4.5,
            fill: tierColor(m.p50_latency_ms),
            opacity: isPareto ? "1" : "0.55"
          }}));
          g.appendChild(el("text", {{
            x: x + side.dx, y: labelY + 4,
            fill: isPareto ? "#eef2f6" : "#9aa5b4",
            "font-size": "11",
            "font-weight": isPareto ? "600" : "400",
            "text-anchor": side.anchor
          }}, `${{m.label}} (${{m[meta.field].toFixed(1)}}%, ${{Math.round(m.p50_latency_ms)}}ms)`));
          g.addEventListener("mouseenter", () => {{
            const sizeStr = m.weight_mb >= 1024 ? (m.weight_mb / 1024).toFixed(2) + " GiB" : m.weight_mb.toFixed(0) + " MB";
            readout.textContent = `${{m.label}} | 权重 ${{sizeStr}} | ${{meta.title}} ${{m[meta.field].toFixed(1)}}% | 松键 P50 ${{m.p50_latency_ms.toFixed(1)}} ms | ${{isPareto ? "帕累托前沿顶点" : "被前沿支配点"}}`;
          }});
          svg.appendChild(g);
        }}
      }}
    }}
    document.querySelectorAll("#metricSwitcher button").forEach(btn => {{
      btn.addEventListener("click", () => {{
        document.querySelectorAll("#metricSwitcher button").forEach(b => b.classList.remove("active"));
        btn.classList.add("active");
        render(btn.dataset.metric);
      }});
    }});
    render("accuracy");
  </script>
</body>
</html>
"##,
        title = xml_escape(&chart.title),
        subtitle = xml_escape(&chart.subtitle),
        clip_count = chart.clip_count,
        table_rows = table_rows,
        chart_json = chart_json,
    )
}
