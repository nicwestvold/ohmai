import Foundation

/// Runs a helper program for a short query, never letting it hold up the caller.
enum BoundedCommand {
    /// Its standard output, or nil if it couldn't start, failed or ran past `timeout`.
    static func run(
        _ executable: URL, _ arguments: [String], timeout: TimeInterval, unsetting: [String] = []
    ) -> String? {
        let process = Process()
        process.executableURL = executable
        process.arguments = arguments
        var environment = ProcessInfo.processInfo.environment
        for name in unsetting { environment[name] = nil }
        process.environment = environment
        let output = Pipe()
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice
        process.standardInput = FileHandle.nullDevice
        do { try process.run() } catch { return nil }
        // A hung program must not hold the read forever: ending the process closes the pipe.
        let deadline = DispatchWorkItem { [process] in if process.isRunning { process.terminate() } }
        DispatchQueue.global().asyncAfter(deadline: .now() + timeout, execute: deadline)
        let data = output.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        deadline.cancel()
        guard process.terminationReason == .exit, process.terminationStatus == 0 else { return nil }
        return String(decoding: data, as: UTF8.self)
    }
}
