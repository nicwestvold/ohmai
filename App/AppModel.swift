import AppKit
import Foundation
import Observation
import OhmaiAdapterSupport
import OhmaiClaudeAdapter
import OhmaiCodexAdapter
import OhmaiPiAdapter
import OhmaiLidXPC
import OhmaiCore
import OhmaiPower
import OhmaiObserver
import os

private let observerLog = Logger(subsystem: "com.westvold.ohmai", category: "observer")

/// What the 16px menu bar icon shows.
enum MenuBarIconState: Equatable {
    case asleep
    case working
    case waiting
    case shades
}

/// Wires power inputs, leases, `Policy`, `AssertionManager` and the lid helper together.
@MainActor
@Observable
final class AppModel {
    let prefsStore: PrefsStore
    let power: PowerMonitor
    let lidRegistration: LidHelperRegistration
    let lidSession: LidSession
    let usage = UsageModel()
    let launchAtLogin = LaunchAtLogin()

    private(set) var leaseBook = LeaseBook()
    /// What the menu shows. Fed from the same inputs as `leaseBook`, but never decides power.
    private(set) var registry = SessionRegistry()
    private(set) var decision: Decision = .allowSleep(.noLeases)
    private(set) var assertionError: AssertionError?

    #if DEBUG
    @ObservationIgnored private var comparison: ObserverComparison?
    #endif
    @ObservationIgnored private let assertions: AssertionManager
    @ObservationIgnored private var observer: WatchClient?
    @ObservationIgnored private var snapshot: WatchSnapshot?
    @ObservationIgnored private var disconnected = false
    @ObservationIgnored private var adapters: [Agent: any SessionAdapter] = [:]
    @ObservationIgnored private var updatingAdapters = false

    private static func makeObserver() -> WatchClient? {
        #if DEBUG
        guard ProcessInfo.processInfo.environment["OHMAI_COMPARE_CLI"] != "1",
              let config = CLIComparison.configuration() else { return nil }
        return WatchClient(executable: config.executable, home: config.home)
        #else
        let binary = Bundle.main.bundleURL.appending(path: "Contents/MacOS/ohmai-observer")
        guard FileManager.default.isExecutableFile(atPath: binary.path) else { return nil }
        // Same team as the app (`OHMAI_TEAM_ID`), so builds from source can use their own.
        let team = Bundle.main.object(forInfoDictionaryKey: "OHMAITeamID") as? String ?? ""
        let identifier = (Bundle.main.bundleIdentifier ?? "") + ".observer"
        guard let requirement = ObserverSignature.requirement(identifier: identifier, team: team) else {
            observerLog.error("No team for the bundled session observer; using Swift adapters")
            return nil
        }
        // Verify before every launch, not just the first: retries and wake restarts
        // must never run a binary that changed while the app was open.
        return WatchClient(executable: binary, home: FileManager.default.homeDirectoryForCurrentUser) { url in
            guard ObserverSignature.isTrusted(url, requirement: requirement) else {
                observerLog.error("Bundled session observer failed its signature check; using Swift adapters")
                return false
            }
            return true
        }
        #endif
    }

    /// Only schedule lease checks while there is a lease.
    @ObservationIgnored private var expiryTimer: Task<Void, Never>?
    @ObservationIgnored private var scheduledExpiry: Date?

    /// How late an expiry check may fire, so the system can coalesce the wakeup.
    private static let expiryTolerance: Duration = .seconds(2)

    init(
        prefsStore: PrefsStore = PrefsStore(),
        power: PowerMonitor = PowerMonitor(),
        assertions: AssertionManager = AssertionManager(),
        lidRegistration: LidHelperRegistration = LidHelperRegistration(),
        lidSession: LidSession? = nil
    ) {
        self.prefsStore = prefsStore
        self.power = power
        self.assertions = assertions
        self.lidRegistration = lidRegistration
        // The team ID reaches code only via Info.plist (`OHMAI_TEAM_ID`).
        let teamID = Bundle.main.object(forInfoDictionaryKey: "OHMAITeamID") as? String ?? ""
        self.lidSession = lidSession ?? LidSession(client: XPCLidHelperClient(teamID: teamID))

        lidRegistration.onChange = { [weak self] in self?.reevaluate() }

        prefsStore.onChange = { [weak self] in self?.refreshSessions() }
        power.onChange = { [weak self] in self?.reevaluate() }
        NotificationCenter.default.addObserver(
            forName: NSApplication.willTerminateNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.observer?.stop()
                self?.adapters.removeAll()
                self?.expiryTimer?.cancel()
                self?.assertions.releaseAll()
                // Best effort: the helper's own 90s lease releases it if this doesn't land.
                self?.lidSession.apply(.allowSleep(.keepAwakeOff), batteryFloorPercent: 100)
                #if DEBUG
                self?.comparison?.stop()
                #endif
            }
        }
        // After sleep, re-check at once rather than trusting a timer scheduled before it.
        NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didWakeNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.resumeObservation()
            }
        }
        if !prefsStore.disableRustObserver {
            observer = Self.makeObserver()
            #if DEBUG
            comparison = CLIComparison.make()
            #endif
        }
        if let observer {
            observer.onSnapshot = { [weak self] snapshot, pid in
                guard let self else { return }
                self.snapshot = snapshot
                if self.observer?.exhausted == true {
                    // Stop retrying for this app launch, including after sleep.
                    self.observer = nil
                    if !disconnected {
                        adapters.removeAll()
                        leaseBook = LeaseBook()
                    }
                    // The Swift adapters confirm what they still see.
                    registry.unconfirm(agents: Set(Agent.allCases), now: .now)
                    refreshSessions()
                } else if snapshot == nil && !disconnected {
                    // Never keep a lease from a dead child. If the retry also
                    // fails, use fresh Swift scans until the next ready frame.
                    adapters.removeAll()
                    leaseBook = LeaseBook()
                    registry.unconfirm(agents: Set(Agent.allCases), now: .now)
                    reevaluate()
                } else {
                    refreshSessions()
                }
                disconnected = snapshot == nil
                #if DEBUG
                if ObserverBenchmark.mode == .rust {
                    ObserverBenchmark.emit(self.observer == nil ? "fallback" : snapshot == nil ? "lost" : "rust",
                                           leaseBook, child: pid, swiftProviders: Array(adapters.keys),
                                           registry: registry)
                }
                #endif
            }
            observer.start()
        } else {
            refreshSessions()
        }
        usage.start()
        launchAtLogin.applyDefaultIfNeeded()
        restoreLidHelperIfNeeded()
        reevaluate()
        #if DEBUG
        if let mode = ObserverBenchmark.mode {
            guard mode == .swift || comparison != nil || observer != nil else { exit(2) }
            comparison?.onBenchmarkSnapshot = { [weak self] snapshot, child in
                guard let self else { return }
                var preview = LeaseBook()
                _ = snapshot?.apply(to: &preview, swiftProviders: [], now: .now, prefs: self.prefsStore.prefs)
                ObserverBenchmark.emit(snapshot == nil ? "lost" : "rust", preview, child: child)
            }
            ObserverBenchmark.connect(self)
        }
        comparison?.start()
        Snapshots.runIfRequested(model: self)
        Snapshots.memoryProbeIfRequested(model: self)
        #endif
    }

    func resumeObservation() {
        if let observer {
            disconnected = false
            observer.restart()
        } else {
            for adapter in adapters.values { adapter.rescan() }
            reevaluate()
        }
        #if DEBUG
        comparison?.restart()
        #endif
    }

    static func makeClaudeAdapter() -> StatusDirectoryAdapter {
        #if DEBUG
        // Debug builds only: point at a scratch directory for manual testing.
        if let dir = ProcessInfo.processInfo.environment["OHMAI_CLAUDE_SESSIONS_DIR"] {
            let directory = URL(fileURLWithPath: dir, isDirectory: true)
            return ClaudeSessions.makeAdapter(
                directory: directory, projects: directory.deletingLastPathComponent().appending(path: "projects"))
        }
        #endif
        return ClaudeSessions.makeAdapter()
    }

    static func makeCodexAdapter() -> CodexRolloutAdapter {
        #if DEBUG
        if let dir = ProcessInfo.processInfo.environment["OHMAI_CODEX_SESSIONS_DIR"] {
            return CodexRolloutAdapter(root: URL(fileURLWithPath: dir, isDirectory: true))
        }
        #endif
        return CodexRolloutAdapter()
    }

    static func makePiAdapter() -> StatusDirectoryAdapter {
        #if DEBUG
        if let dir = ProcessInfo.processInfo.environment["OHMAI_PI_STATUS_DIR"] {
            return PiSessions.makeAdapter(directory: URL(fileURLWithPath: dir, isDirectory: true))
        }
        #endif
        return PiSessions.makeAdapter()
    }

    var powerState: PowerState {
        PowerState(
            source: power.source,
            lowPowerMode: power.lowPowerMode,
            thermal: power.thermal,
            lidHelperApproved: lidRegistration.status == .enabled
        )
    }

    var iconState: MenuBarIconState {
        // Shades only once the helper has actually engaged, not merely when the policy wants it.
        if lidSession.isEngaged { return .shades }
        // A wait past the waiting cap no longer holds a lease, but it still needs you.
        if registry.rows.contains(where: \.needsUser) { return .waiting }
        let leases = leaseBook.leases
        if leases.contains(where: { !$0.isBusy }) { return .waiting }
        if !leases.isEmpty { return .working }
        return .asleep
    }

    var headerFace: HeaderFace {
        if lidSession.isEngaged { return .shades }
        let leases = leaseBook.leases
        guard !leases.isEmpty else { return registry.rows.contains(where: \.needsUser) ? .oh : .asleep }
        if case .allowSleep(let reason) = decision, reason.overridesAgents { return .drowsy }
        if leases.contains(where: { !$0.isBusy }) { return .oh }
        return .focused
    }

    private func refreshSessions() {
        let prefs = prefsStore.prefs
        let providers: Set<Agent>
        if let snapshot {
            let now = Date.now
            snapshot.apply(
                to: &registry, swiftProviders: Set(adapters.keys), now: now, quietLimit: prefs.busyQuietLimit)
            providers = snapshot.apply(
                to: &leaseBook, swiftProviders: Set(adapters.keys), now: now, prefs: prefs)
        } else {
            providers = observer == nil || disconnected ? Set(Agent.allCases) : []
        }
        // start and rescan can synchronously deliver events. Apply one decision
        // after all providers have finished handing off their sessions.
        updatingAdapters = true
        adapters = adapters.filter { providers.contains($0.key) }
        for provider in providers {
            if let adapter = adapters[provider] {
                if adapter.quietLimit != prefs.busyQuietLimit {
                    adapter.quietLimit = prefs.busyQuietLimit
                    adapter.rescan()
                }
                continue
            }
            let adapter = Self.makeAdapter(provider)
            adapters[provider] = adapter
            adapter.onEvents = { [weak self] in self?.handle($0) }
            adapter.quietLimit = prefs.busyQuietLimit
            adapter.start()
        }
        updatingAdapters = false
        reevaluate()
    }

    /// Entry point for adapters. One reevaluation per batch.
    func handle(_ events: [ActivityEvent]) {
        let now = Date.now
        for event in events {
            leaseBook.apply(event, now: now)
            registry.apply(event, now: now)
        }
        if !updatingAdapters { reevaluate() }
        #if DEBUG
        if ObserverBenchmark.mode != nil { ObserverBenchmark.emit("swift", leaseBook, registry: registry) }
        comparison?.observe(events)
        #endif
    }

    func reevaluate() {
        let now = Date.now
        let prefs = prefsStore.prefs
        leaseBook.prune(at: now, prefs: prefs)
        registry.prune(now: now)
        let next = Policy.decide(leases: leaseBook.leases, power: powerState, prefs: prefs, now: now)
        if next != decision { decision = next }
        assertions.apply(decision, keepDisplayAwake: prefs.keepDisplayAwake)
        assertionError = assertions.lastError
        lidSession.apply(decision, batteryFloorPercent: prefs.lidClosedBatteryFloorPercent)
        // Leases decide power; registry deadlines only drop ended and unconfirmed rows.
        let deadlines = [leaseBook.nextExpiry(prefs: prefs), registry.nextDeadline].compactMap { $0 }
        scheduleExpiryCheck(at: deadlines.min(), now: now)
    }

    /// Replacing the app (a manual update) drops the helper's registration. If the user had
    /// lid-closed mode on, they already consented: register again. If macOS wants approval,
    /// the Lid Closed tab and dropdown say so (no System Settings window at launch).
    private func restoreLidHelperIfNeeded() {
        // macOS reports a dropped registration as either "not registered" or "not found".
        // "Not found" can also mean a build without the helper (Debug): only re-register when
        // this bundle actually contains the launchd plist.
        let dropped = lidRegistration.status == .notRegistered || lidRegistration.status == .notFound
        let bundled = FileManager.default.fileExists(atPath: Bundle.main.bundleURL
            .appending(path: "Contents/Library/LaunchDaemons/\(LidHelperXPC.launchdPlistName)").path)
        guard prefsStore.prefs.lidClosedModeEnabled, dropped, bundled else { return }
        lidRegistration.register()
    }

    /// The Settings toggle. Enabling registers the helper (macOS then asks for approval);
    /// disabling releases first, then unregisters.
    func setLidClosedMode(_ enabled: Bool) {
        prefsStore.prefs.lidClosedModeEnabled = enabled
        if enabled {
            lidRegistration.register()
            // macOS doesn't always prompt (e.g. it already notified about this developer),
            // so take the user straight to where approval happens.
            if lidRegistration.status == .requiresApproval { lidRegistration.openLoginItems() }
        } else {
            Task {
                await lidSession.settle()
                await lidRegistration.unregister()
            }
        }
    }

    private func scheduleExpiryCheck(at expiry: Date?, now: Date) {
        guard expiry != scheduledExpiry else { return }
        expiryTimer?.cancel()
        scheduledExpiry = expiry
        guard let expiry else {
            expiryTimer = nil
            return
        }
        let delay = Duration.seconds(max(0, expiry.timeIntervalSince(now)))
        expiryTimer = Task { [weak self] in
            // ContinuousClock keeps counting while the Mac sleeps.
            try? await Task.sleep(for: delay, tolerance: Self.expiryTolerance, clock: .continuous)
            guard !Task.isCancelled, let self else { return }
            self.scheduledExpiry = nil
            self.refreshSessions()
        }
    }
}
