import Foundation
import Security

/// Release builds launch the bundled observer only if it carries a valid signature from
/// the same team as the app, with the expected identifier. A modified, damaged or
/// unsigned observer is refused, and the app falls back to its Swift adapters.
public enum ObserverSignature {
    /// The designated requirement for a Developer ID observer, or nil without a team.
    public static func requirement(identifier: String, team: String) -> String? {
        let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: ".-"))
        guard !team.isEmpty, !identifier.isEmpty,
              team.unicodeScalars.allSatisfy(CharacterSet.alphanumerics.contains),
              identifier.unicodeScalars.allSatisfy(allowed.contains)
        else { return nil }
        return "anchor apple generic and identifier \"\(identifier)\" and certificate leaf[subject.OU] = \"\(team)\""
    }

    /// Checks every architecture against the requirement. Any failure refuses the binary.
    public static func isTrusted(_ executable: URL, requirement text: String) -> Bool {
        var code: SecStaticCode?
        var requirement: SecRequirement?
        guard SecStaticCodeCreateWithPath(executable as CFURL, [], &code) == errSecSuccess,
              let code,
              SecRequirementCreateWithString(text as CFString, [], &requirement) == errSecSuccess,
              let requirement
        else { return false }
        let flags = SecCSFlags(rawValue: kSecCSCheckAllArchitectures | kSecCSStrictValidate)
        return SecStaticCodeCheckValidity(code, flags, requirement) == errSecSuccess
    }
}
