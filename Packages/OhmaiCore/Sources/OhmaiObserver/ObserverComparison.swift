#if DEBUG
import Foundation
import OhmaiCore

/// Debug diagnostics share the same transport as the shipping menu.
@MainActor
public final class ObserverComparison {
    private let client: WatchClient
    private let publish: @MainActor ([Comparison]?) -> Void
    private var swift: [SessionKey: Activity] = [:]
    private var snapshot: WatchSnapshot?
    private var last: [Comparison]?
    private var refresh: Task<Void, Never>?
    public var onBenchmarkSnapshot: (@MainActor (WatchSnapshot?, Int32?) -> Void)?

    public init(
        executable: URL, home: URL, timeout: Duration = .seconds(15), retry: Duration = .seconds(5),
        publish: @escaping @MainActor ([Comparison]?) -> Void
    ) {
        client = WatchClient(executable: executable, home: home, timeout: timeout, retry: retry)
        self.publish = publish
        client.onSnapshot = { [weak self] snapshot, pid in
            guard let self else { return }
            self.snapshot = snapshot
            onBenchmarkSnapshot?(snapshot, pid)
            if snapshot == nil {
                reset()
                publish(nil)
            } else {
                scheduleComparison()
            }
        }
    }

    private func reset() {
        refresh?.cancel()
        refresh = nil
        snapshot = nil
        last = nil
    }

    public func start() { client.start() }
    public func restart() { client.restart() }
    public func stop() {
        client.stop()
        reset()
    }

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

    /// Let both filesystem observers settle before comparing. Heartbeats never
    /// refresh state, and repeated matches never generate a stream of logs.
    private func scheduleComparison() {
        guard snapshot != nil, refresh == nil else { return }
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
}
#endif
