#if canImport(ActivityKit) && canImport(WidgetKit) && canImport(SwiftUI) && os(iOS) && !VOXFLOW_LIBRARY_BUILD
import SwiftUI
import WidgetKit

@main
@available(iOS 18.0, *)
struct VoxFlowLiveActivityBundle: WidgetBundle {
    var body: some Widget {
        VoxFlowLiveActivityWidget()
    }
}
#endif
