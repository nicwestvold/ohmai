#if DEBUG
import Foundation
import OhmaiObserver
import os

@MainActor
enum CLIComparison {
    private static let log = Logger(subsystem: "com.westvold.ohmai.debug", category: "observer")

    static func configuration() -> (executable: URL, home: URL)? {
        let env = ProcessInfo.processInfo.environment
        guard env["OHMAI_COMPARE_CLI"] == "1" else { return nil }
        let executable = Bundle.main.bundleURL.appending(path: "Contents/MacOS/ohmai-observer")
        guard FileManager.default.isExecutableFile(atPath: executable.path) else {
            log.error("Comparison disabled. Build the Debug app with the bundled observer.")
            return nil
        }

        // Never let a partial scratch configuration fall back to real agent directories.
        let roots = [
            "OHMAI_CLAUDE_SESSIONS_DIR": ".claude/sessions",
            "OHMAI_CODEX_SESSIONS_DIR": ".codex/sessions",
            "OHMAI_PI_STATUS_DIR": "Library/Application Support/ohmai/pi",
        ]
        var home = FileManager.default.homeDirectoryForCurrentUser
        if env["OHMAI_USAGE_HOME"] != nil || roots.keys.contains(where: { env[$0] != nil }) {
            guard let path = env["OHMAI_USAGE_HOME"], path.hasPrefix("/"),
                  roots.allSatisfy({ env[$0.key] == URL(filePath: path).appending(path: $0.value).path })
            else {
                log.error("Comparison disabled. Use a single synthetic home for all providers.")
                return nil
            }
            home = URL(filePath: path)
        }
        return (executable, home)
    }

    static func make() -> ObserverComparison? {
        guard ObserverBenchmark.mode != .rust, let config = configuration() else { return nil }
        return ObserverComparison(executable: config.executable, home: config.home) { reports in
            guard let reports else {
                log.notice("Observer disconnected. Awaiting a fresh snapshot.")
                return
            }
            for report in reports {
                let provider = report.agent.rawValue
                guard report.complete else {
                    log.notice("\(provider, privacy: .public) comparison skipped due to incomplete coverage")
                    continue
                }
                let counts = "matched=\(report.matched) swiftOnly=\(report.swiftOnly) cliOnly=\(report.observerOnly) "
                    + "different=\(report.different) unknown=\(report.unknown) openTurns=\(report.openTurns)"
                log.notice("\(provider, privacy: .public) \(counts, privacy: .public)")
            }
        }
    }
}
#endif
