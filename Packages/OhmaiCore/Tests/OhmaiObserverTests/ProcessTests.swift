#if DEBUG
import Foundation
import Testing
import OhmaiCore
import OhmaiAdapterSupport
import OhmaiClaudeAdapter
import OhmaiCodexAdapter
import OhmaiPiAdapter
@testable import OhmaiObserver

private struct SyntheticWriter: OpenFileLookup {
    let rollout: String
    func pids(named name: String) -> [Int32] { [getpid()] }
    func openPaths(of pid: Int32) -> Set<String> { [rollout] }
}

@MainActor
@Suite("Bundled watch process")
struct ProcessTests {
    private func eventually(_ predicate: () -> Bool) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        while !predicate(), ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(40))
        }
        try #require(predicate())
    }

    private func temporaryHome() throws -> URL {
        let dir = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    @Test func stalledChildIsDiscardedAndRestartsThenStops() async throws {
        let home = try temporaryHome()
        defer { try? FileManager.default.removeItem(at: home) }
        let tool = home.appending(path: "observer")
        try """
        #!/bin/sh
        echo $$ >> "$HOME/starts"
        exec /bin/sleep 12
        """.write(to: tool, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: tool.path)
        var losses = 0
        let client = ObserverComparison(
            executable: tool, home: home, timeout: .milliseconds(400), retry: .milliseconds(100)
        ) { if $0 == nil { losses += 1 } }
        client.start()
        defer { client.stop() }
        try await eventually { losses == 2 }
        client.stop()
        try await Task.sleep(for: .milliseconds(550))
        let starts = try String(contentsOf: home.appending(path: "starts"), encoding: .utf8)
        #expect(starts.split(separator: "\n").count == 2)
        #expect(losses == 2)
    }

    @Test func readyThenCrashStopsAfterThreeLossesEvenAcrossWake() async throws {
        let home = try temporaryHome()
        defer { try? FileManager.default.removeItem(at: home) }
        let tool = home.appending(path: "observer")
        try """
        #!/bin/sh
        echo $$ >> "$HOME/starts"
        echo '{"version":1,"seq":0,"event":"snapshot","snapshot":{"version":1,"mode":"live","reports":[{"provider":"claude","coverage":"complete","sessions":[]},{"provider":"codex","coverage":"absent","sessions":[]},{"provider":"pi","coverage":"absent","sessions":[]}]}}'
        echo '{"version":1,"seq":1,"event":"ready"}'
        exit 1
        """.write(to: tool, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: tool.path)
        let client = WatchClient(executable: tool, home: home, retry: .milliseconds(80))
        var states = [Bool]()
        client.onSnapshot = { frame, _ in states.append(frame != nil) }
        client.start()
        defer { client.stop() }
        try await eventually { client.exhausted }
        client.restart()
        client.start()
        try await Task.sleep(for: .milliseconds(350))
        #expect(states == [true, false, true, false, true, false])
        let starts = try String(contentsOf: home.appending(path: "starts"), encoding: .utf8)
        #expect(starts.split(separator: "\n").count == 3)
    }

    @Test func everyLaunchIsVerifiedAndARefusalStopsForGood() async throws {
        let home = try temporaryHome()
        defer { try? FileManager.default.removeItem(at: home) }
        let tool = home.appending(path: "observer")
        try """
        #!/bin/sh
        echo $$ >> "$HOME/starts"
        echo '{"version":1,"seq":0,"event":"snapshot","snapshot":{"version":1,"mode":"live","reports":[{"provider":"claude","coverage":"complete","sessions":[]},{"provider":"codex","coverage":"absent","sessions":[]},{"provider":"pi","coverage":"absent","sessions":[]}]}}'
        echo '{"version":1,"seq":1,"event":"ready"}'
        exit 1
        """.write(to: tool, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: tool.path)
        // The first launch passes. The file is then treated as replaced.
        var checks = [URL]()
        let client = WatchClient(executable: tool, home: home, retry: .milliseconds(80)) { url in
            checks.append(url)
            return checks.count == 1
        }
        var states = [Bool]()
        client.onSnapshot = { frame, _ in states.append(frame != nil) }
        client.start()
        defer { client.stop() }
        try await eventually { client.exhausted }
        // Neither a wake restart nor a direct start may launch or check again.
        client.restart()
        client.start()
        try await Task.sleep(for: .milliseconds(250))
        #expect(checks == [tool, tool])
        #expect(states == [true, false, false])
        let starts = try String(contentsOf: home.appending(path: "starts"), encoding: .utf8)
        #expect(starts.split(separator: "\n").count == 1)
    }

    @Test func refusedFirstLaunchNeverRuns() async throws {
        let home = try temporaryHome()
        defer { try? FileManager.default.removeItem(at: home) }
        let tool = home.appending(path: "observer")
        try "#!/bin/sh\necho $$ >> \"$HOME/starts\"\n".write(to: tool, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: tool.path)
        let client = WatchClient(executable: tool, home: home, retry: .milliseconds(80)) { _ in false }
        var states = [Bool]()
        client.onSnapshot = { frame, _ in states.append(frame != nil) }
        client.start()
        defer { client.stop() }
        #expect(client.exhausted)
        #expect(states == [false])
        try await Task.sleep(for: .milliseconds(150))
        #expect(!FileManager.default.fileExists(atPath: home.appending(path: "starts").path))
    }

    @Test func eofInvalidatesSnapshotBeforeReconnect() async throws {
        let home = try temporaryHome()
        defer { try? FileManager.default.removeItem(at: home) }
        let tool = home.appending(path: "observer")
        let script = """
        #!/bin/sh
        coverage=complete
        if [ -e "$HOME/seen" ]; then coverage=partial; fi
        echo yes > "$HOME/seen"
        echo '{"version":1,"seq":0,"event":"snapshot","snapshot":{"version":1,"mode":"live","reports":[
        {"provider":"claude","coverage":"'"$coverage"'","sessions":[]},
        {"provider":"codex","coverage":"absent","sessions":[]},
        {"provider":"pi","coverage":"absent","sessions":[]}]}}' | /usr/bin/tr -d '\\n'
        echo
        echo '{"version":1,"seq":1,"event":"ready"}'
        exec /bin/sleep 1
        """
        try script.write(to: tool, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: tool.path)
        var states = [Bool?]()
        let client = ObserverComparison(executable: tool, home: home, retry: .milliseconds(100)) {
            states.append($0?.first?.complete)
        }
        client.start()
        defer { client.stop() }
        try await eventually { states.count >= 3 }
        #expect(Array(states.prefix(3)) == [true, nil, false])
    }

    @Test(.enabled(if: ProcessInfo.processInfo.environment["OHMAI_TEST_CLI"] != nil))
    func liveChildAndSwiftAdaptersSeeTheSameSyntheticSessions() async throws {
        let executable = try #require(ProcessInfo.processInfo.environment["OHMAI_TEST_CLI"])
        let home = try temporaryHome()
        defer { try? FileManager.default.removeItem(at: home) }
        let claudeDir = home.appending(path: ".claude/sessions")
        let piDir = home.appending(path: "Library/Application Support/ohmai/pi")
        let codexDir = home.appending(path: ".codex/sessions")
        for dir in [claudeDir, piDir, codexDir] {
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        }
        let pid = getpid()
        let ms = Int(Date.now.timeIntervalSince1970 * 1000)
        let status = #"{"v":1,"pid":\#(pid),"startedAt":\#(ms),"statusUpdatedAt":\#(ms),"sessionId":"demo","status":"waiting"}"#
        for dir in [claudeDir, piDir] {
            try Data(status.utf8).write(to: dir.appending(path: "\(pid).json"))
        }
        let rollout = codexDir.appending(path: "rollout-demo.jsonl")
        let sample = """
        {"timestamp":"2025-01-01T00:00:00Z","ordinal":0,"type":"session_meta","payload":{"id":"demo"}}
        {"timestamp":"2025-01-01T00:00:01Z","ordinal":1,"type":"event_msg","payload":{"type":"task_started"}}

        """
        try Data(sample.utf8).write(to: rollout)
        let claude = ClaudeSessions.makeAdapter(directory: claudeDir)
        let pi = PiSessions.makeAdapter(directory: piDir)
        let codex = CodexRolloutAdapter(root: codexDir, probe: .init(files: SyntheticWriter(rollout: rollout.path)))
        var updates = [[Comparison]?]()
        let client = ObserverComparison(executable: URL(fileURLWithPath: executable), home: home) { updates.append($0) }
        claude.onEvents = { client.observe($0) }
        pi.onEvents = { client.observe($0) }
        codex.onEvents = { client.observe($0) }
        claude.start()
        pi.start()
        codex.start()
        client.start()
        defer { client.stop() }
        try await eventually { !updates.isEmpty }
        let first = try #require(updates[0])
        #expect(first.count == 3)
        #expect(first.allSatisfy { $0.complete && $0.different == 0 && $0.observerOnly == 0 && $0.swiftOnly == 0 })
        #expect(first.filter { $0.agent != .codex }.allSatisfy { $0.matched == 1 })
        #expect(first.first { $0.agent == .codex }?.openTurns == 1)
        try FileManager.default.removeItem(at: piDir.appending(path: "\(pid).json"))
        pi.rescan()
        try await eventually {
            guard let latest = updates.last ?? nil, let item = latest.first(where: { $0.agent == .pi }) else { return false }
            return item.complete && item.matched == 0 && item.observerOnly == 0 && item.swiftOnly == 0
        }
        let count = updates.count
        client.restart()
        #expect(updates[count] == nil)
        try await eventually { updates.count > count + 1 }
        #expect(updates.last! == updates[count - 1])
        #expect(!FileManager.default.fileExists(atPath: home.appending(path: ".local/share/ohmai/usage.sqlite").path))
    }
}
#endif
