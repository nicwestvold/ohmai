import Foundation
import OhmaiAdapterSupport
import Testing

struct CodexTerminalTests {
    private let thread = "01a27b77-ec2a-7653-8a60-407b4838e2b3"

    @Test func aResumedThreadIsMatchedByItsId() {
        let clients = [
            CodexClient(pid: 10, resumed: nil, folder: "/work/a"),
            CodexClient(pid: 11, resumed: thread, folder: "/elsewhere"),
        ]
        #expect(CodexTerminal.find(thread: thread, project: "/work/a", among: clients) == 11)
    }

    @Test func otherwiseTheOneCodexInTheProjectFolder() {
        let clients = [
            CodexClient(pid: 10, resumed: nil, folder: "/work/a"),
            CodexClient(pid: 12, resumed: nil, folder: "/work/b/"),
        ]
        #expect(CodexTerminal.find(thread: thread, project: "/work/b", among: clients) == 12)
        #expect(CodexTerminal.find(thread: thread, project: "/work/c", among: clients) == nil)
        #expect(CodexTerminal.find(thread: thread, project: nil, among: clients) == nil)
    }

    @Test func twoInTheSameFolderIsAGuessSoNoMatch() {
        let clients = [
            CodexClient(pid: 10, resumed: nil, folder: "/work/a"),
            CodexClient(pid: 13, resumed: nil, folder: "/work/a"),
        ]
        #expect(CodexTerminal.find(thread: thread, project: "/work/a", among: clients) == nil)
    }

    @Test func onlyAUUIDAfterResumeCounts() {
        #expect(CodexTerminal.resumedThread(arguments: ["codex", "resume", thread]) == thread)
        #expect(CodexTerminal.resumedThread(arguments: ["codex", "-m", "x", "resume", thread.uppercased()]) == thread)
        #expect(CodexTerminal.resumedThread(arguments: ["codex", "resume", "--last"]) == nil)
        #expect(CodexTerminal.resumedThread(arguments: ["codex", "resume"]) == nil)
        #expect(CodexTerminal.resumedThread(arguments: ["codex", "please resume the work"]) == nil)
        #expect(CodexTerminal.resumedThread(arguments: ["resume", thread]) == nil)
    }
}
