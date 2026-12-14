import Foundation
import Testing
@testable import OhmaiObserver

@Suite("Observer signature")
struct SignatureTests {
    @Test func requirementNamesTheTeamAndIdentifier() {
        #expect(ObserverSignature.requirement(identifier: "com.example.app.observer", team: "ABCDE12345")
            == "anchor apple generic and identifier \"com.example.app.observer\" and certificate leaf[subject.OU] = \"ABCDE12345\"")
    }

    @Test(arguments: [
        ("com.example.app.observer", ""),
        ("", "ABCDE12345"),
        ("com.example\" or anchor apple", "ABCDE12345"),
        ("com.example.app.observer", "ABC\" or true"),
        ("com.example.app.observer", "ABC DE"),
    ])
    func refusesMissingOrInjectedValues(identifier: String, team: String) {
        #expect(ObserverSignature.requirement(identifier: identifier, team: team) == nil)
    }

    @Test func refusesUnsignedAndAdHocBinaries() throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let binary = dir.appending(path: "ohmai-observer")
        try FileManager.default.copyItem(at: URL(filePath: "/usr/bin/true"), to: binary)
        let requirement = try #require(
            ObserverSignature.requirement(identifier: "com.example.app.observer", team: "ABCDE12345"))
        // A copy keeps Apple's platform signature, which never matches a team requirement.
        #expect(!ObserverSignature.isTrusted(binary, requirement: requirement))
        let sign = Process()
        sign.executableURL = URL(filePath: "/usr/bin/codesign")
        sign.arguments = ["--force", "--sign", "-", "--identifier", "com.example.app.observer", binary.path]
        try sign.run()
        sign.waitUntilExit()
        #expect(sign.terminationStatus == 0)
        #expect(!ObserverSignature.isTrusted(binary, requirement: requirement))
        #expect(!ObserverSignature.isTrusted(dir.appending(path: "missing"), requirement: requirement))
    }

    /// Point at a Developer ID observer, e.g. from `release-check`, to check acceptance:
    /// `OHMAI_TEST_SIGNED_OBSERVER=…/ohmai.app/Contents/MacOS/ohmai-observer OHMAI_TEST_TEAM=…`
    @Test(.enabled(if: ProcessInfo.processInfo.environment["OHMAI_TEST_SIGNED_OBSERVER"] != nil))
    func acceptsTheSignedReleaseObserver() throws {
        let env = ProcessInfo.processInfo.environment
        let binary = URL(filePath: try #require(env["OHMAI_TEST_SIGNED_OBSERVER"]))
        let team = try #require(env["OHMAI_TEST_TEAM"])
        let identifier = env["OHMAI_TEST_OBSERVER_ID"] ?? "com.westvold.ohmai.observer"
        let requirement = try #require(ObserverSignature.requirement(identifier: identifier, team: team))
        #expect(ObserverSignature.isTrusted(binary, requirement: requirement))
        #expect(!ObserverSignature.isTrusted(
            binary, requirement: try #require(ObserverSignature.requirement(identifier: identifier, team: "ZZZZZ99999"))))
    }
}
