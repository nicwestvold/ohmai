import AppKit
import OhmaiAdapterSupport
import OhmaiCore
import os

private let log = Logger(subsystem: "com.westvold.ohmai", category: "focus")

/// Brings forward the app that shows a session's terminal. In tmux it also switches the
/// most recently used attached client to the session's pane. It doesn't pick the app's
/// tab or window: that needs each terminal's own scripting.
enum TerminalFocus {
    /// Background servers that run shells for an app with another bundle ID.
    /// Rex runs its terminals under "Rex Server", in Rex's support folder.
    private static let rexServer = "com.superlogical.rex.server"
    /// Where each clicked session was found in Rex, so the next click checks one block first.
    private static let rexPlaces = RexPlaces()
    private static let appForServer = [rexServer: "com.superlogical.rex"]

    /// Claude and pi record the pid of the process in the terminal. Codex records none: its
    /// rollouts are written by a background app-server, so its terminal `codex` process is
    /// found when clicked.
    static func canFocus(_ row: SessionRow) -> Bool {
        row.key.agent == .codex ? !row.key.sessionId.isEmpty : row.key.pid > 0
    }

    /// Activates the session's terminal app. False when none was found (the process is
    /// gone, it runs in tmux with no client attached, or no terminal Codex matches).
    @MainActor
    static func focus(_ row: SessionRow) async -> Bool {
        guard canFocus(row) else { return false }
        let key = row.key, project = row.project
        // Reading processes and running tmux or Rex: keep it off the main thread.
        guard let appPid = await Task.detached(operation: { () -> Int32? in
                  guard let pid = terminalProcess(key, project: project) else { return nil }
                  return locate(pid)
              }).value,
              let app = NSRunningApplication(processIdentifier: appPid) else {
            log.info("No terminal app found for a \(key.agent.rawValue, privacy: .public) session")
            return false
        }
        NSApp.yieldActivation(to: app)
        let activated = app.activate()
        log.info("Brought \(app.bundleIdentifier ?? "an app", privacy: .public) forward: \(activated, privacy: .public)")
        return activated
    }

    /// The process in the session's terminal: the recorded one, or for Codex the terminal
    /// `codex` showing the thread.
    private static func terminalProcess(_ key: SessionKey, project: String?) -> Int32? {
        guard key.agent == .codex else { return key.pid }
        let clients = CodexTerminal.clients(in: DarwinProcessTable())
        let pid = CodexTerminal.find(thread: key.sessionId, project: project, among: clients)
        if pid == nil { log.info("No single terminal Codex matched the session (\(clients.count, privacy: .public) running)") }
        return pid
    }

    /// The pid of the app to activate, after switching tmux to the pane when it's in one.
    private static func locate(_ pid: Int32) -> Int32? {
        let table = DarwinProcessTable()
        if let found = Tmux.locate(pid, in: table), let runner = TmuxProcess(server: found.server) {
            let tmux = Tmux(runner: runner)
            if let pane = tmux.pane(server: found.server, panePid: found.panePid) {
                for client in tmux.clients() {
                    guard let app = TerminalHost.find(for: client.pid, in: table, resolve: appPid(for:)) else { continue }
                    let switched = tmux.show(pane: pane, on: client)
                    log.info("Switched a tmux client to the session's pane: \(switched, privacy: .public)")
                    return app
                }
                log.info("The session's tmux pane has no attached client in a terminal app")
                return nil
            }
        }
        showInRex(pid, in: table)
        return TerminalHost.find(for: pid, in: table, resolve: appPid(for:))
    }

    /// In Rex, switches the app to the session's block. Only works with Rex's Remote Control
    /// on; otherwise Rex just comes forward on whatever it showed.
    private static func showInRex(_ pid: Int32, in table: some ProcessTable) {
        let chain = TerminalHost.ancestors(of: pid, in: table)
        guard let server = chain.first(where: { $0.name == "rex" && bundleIdentifier(of: $0.pid) == rexServer }),
              let runner = RexProcess(server: server.pid) else { return }
        let rex = Rex(runner: runner)
        let found = rex.locate(containing: chain.map(\.pid), hint: rexPlaces.place(for: pid))
        guard let place = found.place, let client = found.client else {
            log.info("Rex: couldn't find the session's block")
            return
        }
        rexPlaces.remember(place, for: pid)
        if rex.show(place, on: client) {
            log.info("Rex: showed the session's block")
        } else {
            log.info("Rex: the app didn't switch (Remote Control is off in Rex's settings, or the action failed)")
        }
    }

    private static func appPid(for pid: Int32) -> Int32? {
        guard pid != ProcessInfo.processInfo.processIdentifier else { return nil }
        if let running = NSRunningApplication(processIdentifier: pid), running.activationPolicy == .regular {
            return pid
        }
        // Rex Server isn't registered with Launch Services, so only its bundle on disk names it.
        if let id = bundleIdentifier(of: pid), let appID = appForServer[id] {
            return NSRunningApplication.runningApplications(withBundleIdentifier: appID).first?.processIdentifier
        }
        return nil
    }

    /// The bundle ID of the `.app` the process's executable sits in, or nil.
    private static func bundleIdentifier(of pid: Int32) -> String? {
        var buffer = [CChar](repeating: 0, count: Int(MAXPATHLEN) * 4)
        guard proc_pidpath(pid, &buffer, UInt32(buffer.count)) > 0 else { return nil }
        var url = URL(fileURLWithPath: String(decoding: buffer.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self))
        while url.pathExtension != "app" {
            guard url.pathComponents.count > 1 else { return nil }
            url.deleteLastPathComponent()
        }
        return Bundle(url: url)?.bundleIdentifier
    }
}

/// The Rex block each clicked session was last found in, by the session's pid. A guess the
/// next click verifies, never trusted on its own. Bounded, and gone when ohmai quits.
private final class RexPlaces: @unchecked Sendable {
    private static let limit = 64
    private let lock = NSLock()
    private var places: [Int32: RexPlace] = [:]

    func place(for pid: Int32) -> RexPlace? {
        lock.lock()
        defer { lock.unlock() }
        return places[pid]
    }

    func remember(_ place: RexPlace, for pid: Int32) {
        lock.lock()
        defer { lock.unlock() }
        if places[pid] == nil, places.count >= Self.limit { places.removeAll() }
        places[pid] = place
    }
}
