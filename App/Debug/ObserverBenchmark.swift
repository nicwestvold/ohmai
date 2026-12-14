#if DEBUG
import AppKit
import OhmaiCore
import OhmaiPower

/// Only scripts/check-observers.py opts in. Keep the same menu, usage importer
/// and policy in each configuration. Neither OS power interface is reachable.
@MainActor
enum ObserverBenchmark: String {
    case swift, both, rust

    static let mode: ObserverBenchmark? = {
        let env = ProcessInfo.processInfo.environment
        guard let name = env["OHMAI_BENCH_OBSERVERS"] else { return nil }
        guard let mode = Self(rawValue: name),
              let root = env["OHMAI_USAGE_HOME"], root.hasPrefix("/"),
              URL(filePath: root).lastPathComponent.hasPrefix("ohmai-bench-"),
              env["OHMAI_CLAUDE_SESSIONS_DIR"] == root + "/.claude/sessions",
              env["OHMAI_CODEX_SESSIONS_DIR"] == root + "/.codex/sessions",
              env["OHMAI_PI_STATUS_DIR"] == root + "/Library/Application Support/ohmai/pi",
              env["OHMAI_LEDGER_DB"] == root + "/usage.sqlite",
              (env["OHMAI_COMPARE_CLI"] == "1") == (mode == .both)
        else { exit(2) }
        return mode
    }()

    static func makeModel() -> AppModel {
        guard mode != nil else { return AppModel() }
        let defaults = UserDefaults(suiteName: UUID().uuidString)!
        defaults.register(defaults: ["disableRustObserver": mode == .swift])
        let store = PrefsStore(defaults: defaults)
        return AppModel(
            prefsStore: store, assertions: AssertionManager(assertions: FakePower()),
            lidSession: LidSession(client: FakeLid()))
    }

    static func connect(_ model: AppModel) {
        FileHandle.standardInput.readabilityHandler = { [weak model] input in
            let data = input.availableData
            Task { @MainActor in
                if data == Data("wake\n".utf8) {
                    model?.resumeObservation()
                    emit("wake")
                } else {
                    NSApp.terminate(nil)
                }
            }
        }
        emit("startup")
    }

    /// Aggregate visible state, never IDs, paths, prompts or transcript bytes.
    static func emit(_ source: String, _ book: LeaseBook = LeaseBook(), child: Int32? = nil,
                     swiftProviders: [Agent] = [], registry: SessionRegistry? = nil) {
        var values: [String: Any] = ["source": source]
        if let registry {
            // What the menu lists: [needs you, working, quiet, done, unconfirmed, ended].
            let rows = registry.rowsByKey.values
            values["registry"] = [
                rows.count(where: \.needsUser),
                rows.count(where: { $0.isCurrent && $0.observed == .working }),
                rows.count(where: { $0.isCurrent && $0.observed == .quiet }),
                rows.count(where: { $0.isCurrent && $0.observed == .idle }),
                rows.count(where: { $0.condition == .unconfirmed }),
                rows.count(where: \.hasEnded),
            ]
        }
        if let child { values["child"] = child }
        values["swiftProviders"] = swiftProviders.map(\.rawValue).sorted()
        for agent in Agent.allCases {
            let leases = book.leasesBySession.values.filter { $0.session.agent == agent }
            values[agent.rawValue] = [leases.count(where: { $0.isBusy }), leases.count(where: { !$0.isBusy })]
        }
        guard var data = try? JSONSerialization.data(withJSONObject: values) else { return }
        data.append(10)
        try? FileHandle.standardOutput.write(contentsOf: data)
    }
}

private struct FakePower: PowerAssertions {
    func create(_ kind: AssertionKind, reason: String) throws -> AssertionToken { AssertionToken(rawValue: 1) }
    func release(_ token: AssertionToken) {}
}

private final class FakeLid: LidHelperClient {
    func engage(leaseSeconds: Int, batteryFloorPercent: Int) async -> Result<Void, LidHelperError> {
        .failure(.refused("Benchmark"))
    }
    func renew(leaseSeconds: Int, batteryFloorPercent: Int) async -> Bool { false }
    func release() async -> Bool { true }
    func version() async -> String? { nil }
}
#endif
