import Foundation
import Testing
@testable import OhmaiAdapterSupport

/// Called from several threads at once by the parallel lookup.
private final class FakeRex: RexRunning, @unchecked Sendable {
    private let lock = NSLock()
    private let replies: [String: String]
    private var recorded: [[String]] = []
    init(_ replies: [String: String]) { self.replies = replies }
    var calls: [[String]] { lock.lock(); defer { lock.unlock() }; return recorded }
    /// Replies are keyed by the arguments before `--autostart=false`, joined by spaces.
    func run(_ arguments: [String]) -> String? {
        lock.lock()
        defer { lock.unlock() }
        recorded.append(arguments)
        return replies[arguments.dropLast().joined(separator: " ")]
    }
}

@Suite("Rex")
struct RexTests {
    private let world: [String: String] = [
        "ls --json --short=false": #"{"sessions":[{"session_id":"s1","label":"one"},{"session_id":"s2","label":"two"}]}"#,
        "block ls -s s1 --json --short=false": #"{"blocks":[{"block_id":"b1","window_id":"w1","label":"x"}]}"#,
        "block ls -s s2 --json --short=false":
            #"{"blocks":[{"block_id":"b2","window_id":"w2"},{"block_id":"b3","window_id":"w3"}]}"#,
        "block call process --block b1 -s s1": #"{"child":{"pid":100,"path":"/bin/login"},"foreground":{"pid":101,"cwd":"/x"}}"#,
        "block call process --block b2 -s s2": #"{"child":{"pid":200}}"#,
        "block call process --block b3 -s s2": #"{"child":{"pid":300}}"#,
        "client ls --json": #"{"clients":[{"client_id":"cli"},{"client_id":"app1","info":{"kind":"app"}}]}"#,
    ]

    @Test func findsTheBlockWhoseTerminalStartedTheSession() {
        let rex = Rex(runner: FakeRex(world))
        // claude 302 → zsh 301 → login 300, the process block b3's terminal started.
        #expect(rex.place(containing: [302, 301, 300, 1]) == RexPlace(session: "s2", window: "w3", block: "b3"))
        #expect(rex.place(containing: [999]) == nil)
    }

    @Test func aRememberedBlockIsCheckedWithOneCall() {
        let fake = FakeRex(world)
        let hint = RexPlace(session: "s2", window: "w3", block: "b3")
        #expect(Rex(runner: fake).place(containing: [302, 301, 300], hint: hint) == hint)
        #expect(fake.calls.count == 1)
    }

    @Test func aStaleGuessFallsBackToTheFullSearch() {
        let fake = FakeRex(world)
        // The session moved: the remembered block now runs something else.
        let stale = RexPlace(session: "s1", window: "w1", block: "b1")
        #expect(Rex(runner: fake).place(containing: [302, 301, 300], hint: stale)
            == RexPlace(session: "s2", window: "w3", block: "b3"))
    }

    @Test func locateFindsTheBlockAndTheAppTogether() {
        let found = Rex(runner: FakeRex(world)).locate(containing: [300])
        #expect(found.place == RexPlace(session: "s2", window: "w3", block: "b3"))
        #expect(found.client == "app1")
    }

    @Test func neverStartsARexServer() {
        let fake = FakeRex(world)
        _ = Rex(runner: fake).place(containing: [300])
        #expect(!fake.calls.isEmpty)
        #expect(fake.calls.allSatisfy { $0.last == "--autostart=false" })
    }

    @Test func findsTheAppsConnection() {
        #expect(Rex(runner: FakeRex(world)).appClient() == "app1")
        #expect(Rex(runner: FakeRex([:])).appClient() == nil)
    }

    @Test func showSelectsTheSessionThenTheBlock() {
        var replies = world
        replies["-C app1 do session.select session_id=s2 window_id=w3"] = ""
        replies["focus b3 -s s2"] = ""
        let fake = FakeRex(replies)
        #expect(Rex(runner: fake).show(RexPlace(session: "s2", window: "w3", block: "b3"), on: "app1"))
        #expect(fake.calls.map { $0.first } == ["-C", "focus"])
    }

    @Test func remoteControlOffFailsWithoutFocusing() {
        // Rex.app refuses actions unless Remote Control is on: the command fails.
        let fake = FakeRex(world)
        #expect(!Rex(runner: fake).show(RexPlace(session: "s2", window: "w3", block: "b3"), on: "app1"))
        #expect(fake.calls.count == 1)
    }

    @Test func idsThatCouldBeOptionsAreRefused() {
        let fake = FakeRex(["ls --json --short=false": #"{"sessions":[{"session_id":"-C"},{"session_id":"a b"}]}"#])
        #expect(Rex(runner: fake).place(containing: [1]) == nil)
        #expect(fake.calls.count == 1)
        #expect(!Rex(runner: fake).show(RexPlace(session: "--x", window: "w", block: "b"), on: "app"))
        #expect(Rex.isID("abc-DEF_123") && Rex.isID("session:01a2759a-8968-743a"))
        #expect(!Rex.isID("") && !Rex.isID("-x") && !Rex.isID("a=b") && !Rex.isID("é"))
    }
}
