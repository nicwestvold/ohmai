import AppKit
import OhmaiAdapterSupport
import OhmaiCore

/// Brings forward the app that shows a session's terminal. The app only, not the tab:
/// selecting the exact tab needs each terminal's own scripting, and is a later step.
@MainActor
enum TerminalFocus {
    /// Background servers that run shells for an app with another bundle ID.
    /// Rex runs its terminals under "Rex Server", in Rex's support folder.
    private static let appForServer = ["com.superlogical.rex.server": "com.superlogical.rex"]

    /// Claude and pi record the pid of the process in the terminal. Codex's recorded
    /// process is its background app-server, whose parent says nothing about the session.
    static func canFocus(_ key: SessionKey) -> Bool {
        key.pid > 0 && key.agent != .codex
    }

    /// Activates the session's terminal app. False when none was found (the process is
    /// gone, or it runs in tmux with no client attached).
    @discardableResult
    static func focus(_ key: SessionKey) -> Bool {
        guard canFocus(key) else { return false }
        let table = DarwinProcessTable()
        guard let app = TerminalHost.find(for: key.pid, in: table, resolve: app(for:)) else { return false }
        NSApp.yieldActivation(to: app)
        return app.activate()
    }

    private static func app(for pid: Int32) -> NSRunningApplication? {
        guard let running = NSRunningApplication(processIdentifier: pid),
              running.processIdentifier != ProcessInfo.processInfo.processIdentifier else { return nil }
        if running.activationPolicy == .regular { return running }
        if let id = running.bundleIdentifier, let appID = appForServer[id] {
            return NSRunningApplication.runningApplications(withBundleIdentifier: appID).first
        }
        return nil
    }
}
