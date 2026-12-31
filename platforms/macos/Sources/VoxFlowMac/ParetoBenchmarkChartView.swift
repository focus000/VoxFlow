import AppKit
import RustCoreBridge
import SwiftUI

/// Inline native SwiftUI Weight-vs-Accuracy Pareto benchmark chart rendering log10 local weights, monotonic Pareto staircase, latency-tier dots, and right-hand Magpie Cloud Reference Rail.
public struct ParetoBenchmarkChartView: View {
    public let chart: VoxParetoBenchmarkChart
    @Binding public var selectedMetric: VoxChartYMetric
    public let palette: VoxResolvedPalette
    public let onExportAndOpenHTML: () -> Void
    public let onSaveSVG: () -> Void

    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    public init(
        chart: VoxParetoBenchmarkChart,
        selectedMetric: Binding<VoxChartYMetric>,
        palette: VoxResolvedPalette,
        onExportAndOpenHTML: @escaping () -> Void,
        onSaveSVG: @escaping () -> Void
    ) {
        self.chart = chart
        self._selectedMetric = selectedMetric
        self.palette = palette
        self.onExportAndOpenHTML = onExportAndOpenHTML
        self.onSaveSVG = onSaveSVG
    }

    public var body: some View {
        let p = palette

        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 10) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(chart.title)
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(p.inkPrimary.swiftUIColor)

                    Text("\(chart.subtitle) · N=\(chart.clipCount) clips")
                        .font(.system(size: 11).monospacedDigit())
                        .foregroundStyle(p.inkSecondary.swiftUIColor)
                }

                Spacer()

                HStack(spacing: 4) {
                    ForEach(VoxChartYMetric.allCases) { metric in
                        let active = (selectedMetric == metric)
                        Button {
                            withAnimation(AppleDesignTokens.enterAnimation(reduceMotion: reduceMotion)) {
                                selectedMetric = metric
                            }
                        } label: {
                            Text(metric.buttonTitle)
                                .font(.system(size: 10, weight: active ? .semibold : .medium).monospacedDigit())
                                .foregroundStyle(active ? p.inkPrimary.swiftUIColor : p.inkSecondary.swiftUIColor)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 5)
                                .background(
                                    RoundedRectangle(cornerRadius: 6, style: .continuous)
                                        .fill(active ? p.signalPolishSoft.swiftUIColor : Color.clear)
                                )
                                .overlay(
                                    RoundedRectangle(cornerRadius: 6, style: .continuous)
                                        .strokeBorder(
                                            active ? p.signalPolish.swiftUIColor : Color.clear,
                                            lineWidth: 1
                                        )
                                )
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(3)
                .background(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .fill(p.surfaceCard.swiftUIColor)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .strokeBorder(p.borderHairline.swiftUIColor, lineWidth: 1)
                )
            }

            HStack(spacing: 14) {
                legendDotItem(color: p.signalRec.swiftUIColor, text: "<= 120 ms 即时上屏档", palette: p)
                legendDotItem(color: p.signalPolish.swiftUIColor, text: "120..1000 ms 亚秒档", palette: p)
                legendDotItem(color: p.signalLocked.swiftUIColor, text: "> 1000 ms 离线重型档", palette: p)
                legendLineItem(color: p.signalRec.swiftUIColor, dashed: false, text: "本地开源帕累托前沿", palette: p)
                legendLineItem(color: p.inkSecondary.swiftUIColor, dashed: true, text: "Magpie 闭源云端参考线", palette: p)

                Spacer()

                Button("Save SVG") {
                    onSaveSVG()
                }
                .controlSize(.small)
                .buttonStyle(.bordered)

                Button("Export & Open HTML Report") {
                    onExportAndOpenHTML()
                }
                .controlSize(.small)
                .buttonStyle(.borderedProminent)
                .tint(p.signalPolish.swiftUIColor)
            }

            paretoCanvas(palette: p)
                .frame(height: 356)
        }
        .padding(12)
        .background(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(p.surfaceCompanion.swiftUIColor)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .strokeBorder(p.borderHairline.swiftUIColor, lineWidth: 1)
        )
    }

    @ViewBuilder
    private func paretoCanvas(palette p: VoxResolvedPalette) -> some View {
        let metric = selectedMetric

        Canvas { context, size in
            let padLeft: Double = 56.0
            let padTop: Double = 18.0
            let padBottom: Double = 46.0
            let railGap: Double = 14.0
            let railWidth: Double = min(230.0, max(172.0, Double(size.width) * 0.23))
            let plotWidth = max(180.0, Double(size.width) - padLeft - railGap - railWidth - 10.0)
            let plotHeight = max(140.0, Double(size.height) - padTop - padBottom)
            let railX = padLeft + plotWidth + railGap

            let localMBs = chart.localPoints.map(\.weightMB)
            let (minMB, maxMB) = VoxParetoBenchmarkChart.computeXBoundsMB(localMBs: localMBs)

            let allMetricVals = chart.localPoints.map { $0.metricValue(metric) }
                + chart.cloudRefs.map { $0.metricValue(metric) }
            let (minY, maxY) = VoxParetoBenchmarkChart.computeYBounds(values: allMetricVals)

            func xOfMB(_ mb: Double) -> Double {
                let minLog = log10(max(1.0, minMB))
                let maxLog = log10(max(minMB + 1.0, maxMB))
                let curLog = log10(max(1.0, mb))
                let frac = min(1.0, max(0.0, (curLog - minLog) / (maxLog - minLog)))
                return padLeft + frac * plotWidth
            }

            func yOfPct(_ val: Double) -> Double {
                let span = max(1.0e-6, maxY - minY)
                let frac = min(1.0, max(0.0, (val - minY) / span))
                return padTop + plotHeight - frac * plotHeight
            }

            func tierColor(ms: Double) -> Color {
                if ms <= 120.0 {
                    return p.signalRec.swiftUIColor
                } else if ms <= 1_000.0 {
                    return p.signalPolish.swiftUIColor
                } else {
                    return p.signalLocked.swiftUIColor
                }
            }

            let railRect = CGRect(x: railX, y: padTop, width: railWidth, height: plotHeight)
            let railPath = Path(roundedRect: railRect, cornerRadius: 8)
            context.fill(railPath, with: .color(p.surfaceCard.swiftUIColor.opacity(0.65)))
            context.stroke(railPath, with: .color(p.borderHairline.swiftUIColor), lineWidth: 1)

            let railTitle = Text("Magpie 闭源云端参考轨")
                .font(.system(size: 10, weight: .semibold))
                .foregroundColor(p.inkSecondary.swiftUIColor)
            context.draw(railTitle, at: CGPoint(x: railX + 10.0, y: padTop + 14.0), anchor: .leading)

            let ySteps = 5
            for step in 0...ySteps {
                let val = minY + ((maxY - minY) * Double(step)) / Double(ySteps)
                let y = yOfPct(val)
                var gridLine = Path()
                gridLine.move(to: CGPoint(x: padLeft, y: y))
                gridLine.addLine(to: CGPoint(x: padLeft + plotWidth, y: y))
                context.stroke(gridLine, with: .color(p.borderHairline.swiftUIColor), lineWidth: 1)

                let tickText = Text(String(format: "%.1f%%", val))
                    .font(.system(size: 10, weight: .medium).monospacedDigit())
                    .foregroundColor(p.inkSecondary.swiftUIColor)
                context.draw(tickText, at: CGPoint(x: padLeft - 7.0, y: y), anchor: .trailing)
            }

            let xTicks: [(Double, String)] = [
                (64.0, "64 MB"),
                (200.0, "200 MB"),
                (512.0, "512 MB"),
                (1_024.0, "1 GiB"),
                (2_048.0, "2 GiB"),
                (4_096.0, "4 GiB"),
                (8_192.0, "8 GiB")
            ]
            for (tickMB, tickLabel) in xTicks where tickMB >= minMB && tickMB <= maxMB {
                let x = xOfMB(tickMB)
                var vGrid = Path()
                vGrid.move(to: CGPoint(x: x, y: padTop))
                vGrid.addLine(to: CGPoint(x: x, y: padTop + plotHeight))
                context.stroke(vGrid, with: .color(p.borderHairline.swiftUIColor.opacity(0.65)), lineWidth: 1)

                let xText = Text(tickLabel)
                    .font(.system(size: 10, weight: .medium).monospacedDigit())
                    .foregroundColor(p.inkSecondary.swiftUIColor)
                context.draw(xText, at: CGPoint(x: x, y: padTop + plotHeight + 13.0), anchor: .center)
            }

            let xCaption = Text("本地模型量化权重总体积 Weight Size (ASR + 激活 SLM, log10 对数坐标) · \(metric.axisTitle)")
                .font(.system(size: 10.5, weight: .medium))
                .foregroundColor(p.inkSecondary.swiftUIColor)
            context.draw(
                xCaption,
                at: CGPoint(x: padLeft + plotWidth * 0.5, y: padTop + plotHeight + 33.0),
                anchor: .center
            )

            let cloudRawTargets: [(Int, Double)] = chart.cloudRefs.enumerated().map { idx, c in
                (idx, yOfPct(c.metricValue(metric)))
            }
            var cloudLabelY = Dictionary(uniqueKeysWithValues: cloudRawTargets)
            for (idx, ly) in VoxParetoBenchmarkChart.deoverlapPositions(
                targets: cloudRawTargets,
                minGap: 16.0,
                minY: padTop + 30.0,
                maxY: padTop + plotHeight - 10.0
            ) {
                cloudLabelY[idx] = ly
            }

            for (idx, cloud) in chart.cloudRefs.enumerated() {
                let val = cloud.metricValue(metric)
                let y = yOfPct(val)
                let ly = cloudLabelY[idx] ?? y

                var ceilingPath = Path()
                ceilingPath.move(to: CGPoint(x: padLeft, y: y))
                ceilingPath.addLine(to: CGPoint(x: railX + 10.0, y: y))
                context.stroke(
                    ceilingPath,
                    with: .color(p.inkSecondary.swiftUIColor.opacity(0.55)),
                    style: StrokeStyle(lineWidth: 1.3, dash: [5, 4])
                )

                let dotRect = CGRect(x: railX + 11.0, y: y - 3.5, width: 7.0, height: 7.0)
                context.fill(Path(ellipseIn: dotRect), with: .color(p.inkSecondary.swiftUIColor))

                if abs(ly - y) > 2.0 {
                    var tick = Path()
                    tick.move(to: CGPoint(x: railX + 19.0, y: y))
                    tick.addLine(to: CGPoint(x: railX + 24.0, y: ly))
                    context.stroke(tick, with: .color(p.inkSecondary.swiftUIColor.opacity(0.5)), lineWidth: 1)
                }

                let rawName = cloud.label.replacingOccurrences(of: "Magpie · ", with: "")
                let shortName = rawName.count > 22 ? String(rawName.prefix(21)) + "…" : rawName
                let cloudLabel = Text("\(shortName) \(String(format: "%.1f%%", val))")
                    .font(.system(size: 10, weight: .medium).monospacedDigit())
                    .foregroundColor(p.inkPrimary.swiftUIColor)
                context.draw(cloudLabel, at: CGPoint(x: railX + 26.0, y: ly), anchor: .leading)
            }

            let paretoVertices = chart.localPoints
                .filter { $0.isPareto(for: metric) }
                .sorted { $0.weightBytes < $1.weightBytes }

            if paretoVertices.count > 1 {
                var staircase = Path()
                let p0x = xOfMB(paretoVertices[0].weightMB)
                let p0y = yOfPct(paretoVertices[0].metricValue(metric))
                staircase.move(to: CGPoint(x: p0x, y: p0y))
                for idx in 1..<paretoVertices.count {
                    let px = xOfMB(paretoVertices[idx].weightMB)
                    let prevY = yOfPct(paretoVertices[idx - 1].metricValue(metric))
                    let py = yOfPct(paretoVertices[idx].metricValue(metric))
                    staircase.addLine(to: CGPoint(x: px, y: prevY))
                    staircase.addLine(to: CGPoint(x: px, y: py))
                }
                context.stroke(
                    staircase,
                    with: .color(p.signalRec.swiftUIColor.opacity(0.88)),
                    style: StrokeStyle(lineWidth: 2.2, lineCap: .round, lineJoin: .round)
                )
            }

            let splitX = padLeft + plotWidth * 0.45
            var leftTargets: [(Int, Double)] = []
            var rightTargets: [(Int, Double)] = []
            var coords: [(x: Double, y: Double, labelY: Double, anchorEnd: Bool, isPareto: Bool)] = []

            for (idx, pt) in chart.localPoints.enumerated() {
                let x = xOfMB(pt.weightMB)
                let y = yOfPct(pt.metricValue(metric))
                let isPareto = pt.isPareto(for: metric)
                let anchorEnd = x > splitX
                let targetY = isPareto ? (y - 9.0) : (y + 12.0)
                if anchorEnd {
                    rightTargets.append((idx, targetY))
                } else {
                    leftTargets.append((idx, targetY))
                }
                coords.append((x, y, targetY, anchorEnd, isPareto))
            }

            for (idx, ly) in VoxParetoBenchmarkChart.deoverlapPositions(
                targets: leftTargets,
                minGap: 17.0,
                minY: padTop + 12.0,
                maxY: padTop + plotHeight - 10.0
            ) {
                coords[idx].labelY = ly
            }
            for (idx, ly) in VoxParetoBenchmarkChart.deoverlapPositions(
                targets: rightTargets,
                minGap: 18.0,
                minY: padTop + 12.0,
                maxY: padTop + plotHeight - 10.0
            ) {
                coords[idx].labelY = ly
            }

            for (idx, pt) in chart.localPoints.enumerated() {
                let item = coords[idx]
                let color = tierColor(ms: pt.p50LatencyMs)
                let val = pt.metricValue(metric)
                let dx = item.anchorEnd ? -12.0 : 11.0

                var leader = Path()
                leader.move(to: CGPoint(x: item.x + (dx > 0 ? 5.5 : -5.5), y: item.y))
                leader.addLine(to: CGPoint(x: item.x + dx + (dx > 0 ? -2.0 : 2.0), y: item.labelY))
                context.stroke(
                    leader,
                    with: .color(p.inkSecondary.swiftUIColor.opacity(item.isPareto ? 0.45 : 0.25)),
                    lineWidth: 1
                )

                if item.isPareto {
                    let haloRect = CGRect(x: item.x - 8.5, y: item.y - 8.5, width: 17.0, height: 17.0)
                    context.stroke(Path(ellipseIn: haloRect), with: .color(color.opacity(0.38)), lineWidth: 1.8)
                }

                let radius = item.isPareto ? 5.2 : 4.2
                let dotRect = CGRect(x: item.x - radius, y: item.y - radius, width: radius * 2.0, height: radius * 2.0)
                context.fill(
                    Path(ellipseIn: dotRect),
                    with: .color(color.opacity(item.isPareto ? 1.0 : 0.58))
                )

                let labelText = Text(
                    "\(pt.label) (\(String(format: "%.1f%%", val)), \(String(format: "%.0fms", pt.p50LatencyMs)))"
                )
                .font(.system(size: 10, weight: item.isPareto ? .semibold : .regular).monospacedDigit())
                .foregroundColor(item.isPareto ? p.inkPrimary.swiftUIColor : p.inkSecondary.swiftUIColor)

                context.draw(
                    labelText,
                    at: CGPoint(x: item.x + dx, y: item.labelY),
                    anchor: item.anchorEnd ? .trailing : .leading
                )
            }

            if chart.localPoints.isEmpty && chart.cloudRefs.isEmpty {
                let emptyLabel = Text("Run the Multi-Model Matrix to plot Weight Size vs Accuracy Pareto points.")
                    .font(.system(size: 11))
                    .foregroundColor(p.inkSecondary.swiftUIColor)
                context.draw(
                    emptyLabel,
                    at: CGPoint(x: padLeft + plotWidth * 0.5, y: padTop + plotHeight * 0.5),
                    anchor: .center
                )
            }
        }
    }

    @ViewBuilder
    private func legendDotItem(color: Color, text: String, palette p: VoxResolvedPalette) -> some View {
        HStack(spacing: 5) {
            Circle()
                .fill(color)
                .frame(width: 8, height: 8)
            Text(text)
                .font(.system(size: 10, weight: .medium).monospacedDigit())
                .foregroundStyle(p.inkSecondary.swiftUIColor)
        }
    }

    @ViewBuilder
    private func legendLineItem(color: Color, dashed: Bool, text: String, palette p: VoxResolvedPalette) -> some View {
        HStack(spacing: 5) {
            Canvas { ctx, sz in
                var line = Path()
                line.move(to: CGPoint(x: 0, y: sz.height * 0.5))
                line.addLine(to: CGPoint(x: sz.width, y: sz.height * 0.5))
                ctx.stroke(
                    line,
                    with: .color(color),
                    style: dashed ? StrokeStyle(lineWidth: 1.6, dash: [4, 3]) : StrokeStyle(lineWidth: 2.2)
                )
            }
            .frame(width: 16, height: 8)

            Text(text)
                .font(.system(size: 10, weight: .medium))
                .foregroundStyle(p.inkSecondary.swiftUIColor)
        }
    }
}
