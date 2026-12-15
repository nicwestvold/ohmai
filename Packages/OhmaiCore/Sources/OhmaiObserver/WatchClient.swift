import Foundation
import OhmaiCore
import Synchronization

/// A single app-owned watch process. Every connection must start at sequence zero.
/// A nil delivery withdraws the previous snapshot before a retry or wake.
@MainActor
public final class WatchClient {
    private let executable: URL
    private let home: URL
    private let timeout: Duration
    private let retry: Duration
    // A child can become ready and then crash on the same input every launch.
    // Keep a bounded history across snapshots and deliberate wake restarts.
    private var failures: [ContinuousClock.Instant] = []
    public private(set) var exhausted = false
    private var task: Task<Void, Never>?
    private var watchdog: Task<Void, Never>?
    private var process: Process?
    private var lastFrame: ContinuousClock.Instant = .now
    /// Checked before every launch, including retries and wake restarts. A refusal stops
    /// the client for good, so the app falls back to its Swift adapters.
    private let verify: (@MainActor (URL) -> Bool)?
    public var onSnapshot: (@MainActor (WatchSnapshot?, Int32?) -> Void)?

    public init(
        executable: URL, home: URL, timeout: Duration = .seconds(15), retry: Duration = .seconds(5),
        verify: (@MainActor (URL) -> Bool)? = nil
    ) {
        self.executable = executable
        self.home = home
        self.timeout = timeout
        self.retry = retry
        self.verify = verify
    }

    isolated deinit { stop() }

    public func start() {
        guard !exhausted, task == nil else { return }
        if let verify, !verify(executable) {
            stop()
            exhausted = true
            onSnapshot?(nil, nil)
            return
        }
        let child = Process()
        child.executableURL = executable
        // `--codex-server` listens on the Codex app-server's own control socket, if one is
        // running, for approval and question waits. It never starts a server.
        child.arguments = ["watch", "--json", "--codex-server"]
        // The Swift adapters use the standard home. Do not inherit arbitrary
        // provider, loader or shell overrides from the launching environment.
        child.environment = ["HOME": home.path, "OHMAI_WATCH_USAGE": "0", "OHMAI_APP_OBSERVER": "1"]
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
        let frames = Self.frames(from: pipe.fileHandleForReading, home: home)
        task = Task { [weak self] in
            for await snapshot in frames {
                guard let self, self.process === child, !Task.isCancelled else { return }
                if lastFrame.duration(to: .now) >= timeout { break }
                lastFrame = .now
                if let snapshot {
                    onSnapshot?(snapshot, child.processIdentifier)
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
        let child = process
        process = nil
        if let child, child.isRunning {
            child.terminate()
            // A stopped observer cannot act on pending termination until continued.
            if child.isRunning { _ = child.resume() }
        }
    }

    public func restart() {
        guard !exhausted else { return }
        stop()
        onSnapshot?(nil, nil)
        start()
    }

    private func disconnected() {
        stop()
        let now = ContinuousClock.now
        failures.removeAll { $0.duration(to: now) >= .seconds(120) }
        failures.append(now)
        exhausted = failures.count >= 3
        onSnapshot?(nil, nil)
        guard !exhausted else { return }
        let delay = retry * failures.count
        task = Task { [weak self] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled else { return }
            self?.task = nil
            self?.start()
        }
    }

    /// FileHandle delivers reads on a background queue. Decode there and bound
    /// queued observations even when the main actor is busy.
    private nonisolated static func frames(from handle: FileHandle, home: URL) -> AsyncStream<WatchSnapshot?> {
        let decoder = Mutex(WatchStream(mode: "live", providers: Set(Agent.allCases), home: home))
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
