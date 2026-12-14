#if DEBUG
import Foundation
import OhmaiCore
import Synchronization

/// Launches only the executable supplied by the app. A dropped frame invalidates
/// the entire stream. Reconnection always starts at sequence zero.
@MainActor
public final class ObserverComparison {
    private let executable: URL
    private let home: URL
    private let timeout: Duration
    private let retry: Duration
    private let publish: @MainActor ([Comparison]?) -> Void
    private var swift: [SessionKey: Activity] = [:]
    private var snapshot: WatchSnapshot?
    private var last: [Comparison]?
    private var task: Task<Void, Never>?
    private var watchdog: Task<Void, Never>?
    private var refresh: Task<Void, Never>?
    private var process: Process?
    // The benchmark measures delivery before the comparison settling delay.
    public var compareSwift = true
    public var onBenchmarkSnapshot: (@MainActor (WatchSnapshot?, Int32?) -> Void)?
    private var lastFrame: ContinuousClock.Instant = .now

    public init(
        executable: URL, home: URL, timeout: Duration = .seconds(15), retry: Duration = .seconds(5),
        publish: @escaping @MainActor ([Comparison]?) -> Void
    ) {
        self.executable = executable
        self.home = home
        self.timeout = timeout
        self.retry = retry
        self.publish = publish
    }

    isolated deinit { stop() }

    public func observe(_ events: [ActivityEvent]) {
        var changed = false
        for event in events {
            let next: Activity? = event.activity == .gone ? nil : event.activity
            if swift[event.session] != next {
                swift[event.session] = next
                changed = true
            }
        }
        if changed { scheduleComparison() }
    }

    public func start() {
        guard task == nil else { return }
        let child = Process()
        child.executableURL = executable
        child.arguments = ["watch", "--json"]
        // The Swift adapters use the standard home. Do not inherit arbitrary
        // provider, loader or shell overrides from the launching environment.
        child.environment = ["HOME": home.path, "OHMAI_WATCH_USAGE": "0"]
        child.standardInput = FileHandle.nullDevice
        child.standardError = FileHandle.nullDevice
        let pipe = Pipe()
        child.standardOutput = pipe
        do {
            try child.run()
        } catch {
            disconnected()
            return
        }
        process = child
        lastFrame = .now
        let frames = Self.frames(from: pipe.fileHandleForReading)
        task = Task { [weak self] in
            for await snapshot in frames {
                guard let self, self.process === child, !Task.isCancelled else { return }
                if lastFrame.duration(to: .now) >= timeout { break }
                lastFrame = .now
                if let snapshot {
                    self.snapshot = snapshot
                    onBenchmarkSnapshot?(snapshot, child.processIdentifier)
                    scheduleComparison()
                }
            }
            if self?.process === child { self?.disconnected() }
        }
        watchdog = Task { [weak self, timeout] in
            while let deadline = self?.lastFrame.advanced(by: timeout) {
                try? await Task.sleep(until: deadline, clock: .continuous)
                guard !Task.isCancelled, let self, self.process === child else { return }
                if lastFrame.duration(to: .now) >= timeout {
                    disconnected()
                    return
                }
            }
        }
    }

    public func stop() {
        task?.cancel()
        task = nil
        watchdog?.cancel()
        watchdog = nil
        refresh?.cancel()
        refresh = nil
        let child = process
        process = nil
        if let child, child.isRunning { child.terminate() }
        snapshot = nil
        last = nil
    }

    public func restart() {
        stop()
        onBenchmarkSnapshot?(nil, nil)
        publish(nil)
        start()
    }

    private func disconnected() {
        stop()
        onBenchmarkSnapshot?(nil, nil)
        publish(nil)
        task = Task { [weak self, retry] in
            try? await Task.sleep(for: retry)
            guard !Task.isCancelled else { return }
            self?.task = nil
            self?.start()
        }
    }

    /// Let both filesystem observers settle before comparing. Heartbeats never
    /// refresh state, and repeated matches never generate a stream of logs.
    private func scheduleComparison() {
        guard compareSwift, snapshot != nil, refresh == nil else { return }
        refresh = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(500))
            guard !Task.isCancelled, let self, let snapshot else { return }
            refresh = nil
            let result = snapshot.reports.compactMap { report -> Comparison? in
                guard let agent = Agent(rawValue: report.provider) else { return nil }
                return Comparison(agent: agent, report: report, swift: swift)
            }
            if result != last {
                last = result
                publish(result)
            }
        }
    }

    /// FileHandle delivers reads on a background queue. Decode there and bound
    /// queued observations even when the main actor is busy.
    private nonisolated static func frames(from handle: FileHandle) -> AsyncStream<WatchSnapshot?> {
        let decoder = Mutex(WatchStream(mode: "live", providers: Set(Agent.allCases)))
        return AsyncStream(bufferingPolicy: .bufferingOldest(4)) { stream in
            stream.onTermination = { _ in handle.readabilityHandler = nil }
            handle.readabilityHandler = { input in
                let bytes = input.availableData
                guard !bytes.isEmpty else {
                    stream.finish()
                    return
                }
                do {
                    try decoder.withLock { parser in
                        try parser.read(bytes) { snapshot in
                            if case .dropped = stream.yield(snapshot) { stream.finish() }
                        }
                    }
                } catch {
                    stream.finish()
                }
            }
        }
    }
}
#endif
