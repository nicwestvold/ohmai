import SwiftUI

@main
struct OhmaiApp: App {
    #if DEBUG
    @State private var model = ObserverBenchmark.makeModel()
    #else
    @State private var model = AppModel()
    #endif

    var body: some Scene {
        MenuBarExtra {
            MenuContent(model: model)
        } label: {
            MenuBarIcon(state: model.iconState)
        }
        .menuBarExtraStyle(.window)
        // Settings is an ordinary window (SettingsWindow) so it's freed when closed.
    }
}
