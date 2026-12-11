// The hardware key program for the Mac: keys the Secure Enclave holds, and secrets sealed to
// it. It is what a machine's routes file names as its `helper` (docs/reference.md, The
// routes file); another platform's program takes the same words.
//
// A package of provable's flake (`enclave-key`), built by Nix's Swift against the system's
// CryptoKit, and a build entry of provable's own target, so every admitted commit compiles it.
//
//   enclave-key make-key            -> {"handle": "<base64>", "public": "ecdsa-sha2-nistp256 <base64>"}
//   enclave-key make-key mldsa65    -> {"handle": "mldsa65:<base64>", "public": "mldsa65 <base64>"}
//   enclave-key make-key mldsa65 presence
//                                   -> {"handle": "mldsa65-presence:<base64>", "public": "mldsa65 <base64>"}
//   enclave-key public HANDLE_FILE                              -> the key's SSH public key line
//   enclave-key sign HANDLE_FILE [REASON]  stdin: the bytes     -> the signature, r||s, 64 bytes
//   enclave-key seal                stdin: the secret           -> the sealed box
//   enclave-key open SEALED_FILE                                -> the secret
//
// A handle is what `make-key` printed as "handle", in a file. It and a sealed box are useless
// on any other machine: only this machine's enclave can use them. `sign` is ECDSA with P-256
// over the SHA-256 of the bytes given. A key made as `mldsa65` is an ML-DSA-65 key (FIPS 204,
// secure against a quantum computer), which the enclave holds from macOS 26: its public key
// is the raw key, its handle says its kind, and `sign` gives the ML-DSA signature of the
// bytes themselves, with no context, 3309 bytes. Nothing is kept anywhere but in the files the caller
// names; no Keychain, no prompt, so a background process can use it. But a key made as
// `mldsa65 presence`: the enclave signs with it only once its holder touches the sensor, at each
// signature, and the prompt says REASON (what the signature approves), so no process in the
// holder's account can sign with it alone. Its handle says so; its public key does not.
//
// A sealed box holds its own enclave key: "NCSB1", then three length-prefixed parts (the
// enclave key's handle, a one-time public key, AES-GCM's nonce, ciphertext and tag). The
// AES key comes from the agreement of the two keys, which only the enclave can repeat.
import CryptoKit
import Foundation
import LocalAuthentication
import Security

struct Failure: Error, CustomStringConvertible { let description: String }

let magic = Data("NCSB1".utf8)

func input() -> Data { FileHandle.standardInput.readDataToEndOfFile() }
func output(_ data: Data) { FileHandle.standardOutput.write(data) }

func file(_ path: String) throws -> Data {
    guard let data = FileManager.default.contents(atPath: path) else { throw Failure(description: "\(path): cannot be read") }
    return data
}

func sshString(_ data: Data) -> Data {
    var n = UInt32(data.count).bigEndian
    return Data(bytes: &n, count: 4) + data
}

/// The key as SSH writes it: "ecdsa-sha2-nistp256 <base64 of type, curve, point>".
func sshPublic(_ key: P256.Signing.PublicKey) -> String {
    let blob = sshString(Data("ecdsa-sha2-nistp256".utf8)) + sshString(Data("nistp256".utf8)) + sshString(key.x963Representation)
    return "ecdsa-sha2-nistp256 " + blob.base64EncodedString()
}

func parts(_ box: Data) throws -> [Data] {
    guard box.starts(with: magic) else { throw Failure(description: "not a sealed box") }
    var rest = box.dropFirst(magic.count)
    var out: [Data] = []
    while !rest.isEmpty {
        guard rest.count >= 4 else { throw Failure(description: "sealed box cut short") }
        let n = rest.prefix(4).reduce(0) { $0 << 8 | Int($1) }
        rest = rest.dropFirst(4)
        guard rest.count >= n else { throw Failure(description: "sealed box cut short") }
        out.append(Data(rest.prefix(n)))
        rest = rest.dropFirst(n)
    }
    guard out.count == 3 else { throw Failure(description: "sealed box has \(out.count) parts, not 3") }
    return out
}

func wrapKey(_ shared: SharedSecret, _ once: Data) -> SymmetricKey {
    shared.hkdfDerivedSymmetricKey(using: SHA256.self, salt: once, sharedInfo: magic, outputByteCount: 32)
}

/// The signing key a handle file names.
func signingKey(_ path: String) throws -> SecureEnclave.P256.Signing.PrivateKey {
    let text = String(decoding: try file(path), as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    guard let handle = Data(base64Encoded: text) else { throw Failure(description: "\(path): not a handle") }
    return try SecureEnclave.P256.Signing.PrivateKey(dataRepresentation: handle)
}

/// The ML-DSA-65 key a handle file names, when the handle says it is one. One that asks for
/// its holder's presence asks with `reason` as the prompt's words.
@available(macOS 26.0, *)
func postQuantumKey(_ path: String, reason: String? = nil) throws -> SecureEnclave.MLDSA65.PrivateKey? {
    let text = String(decoding: try file(path), as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    for prefix in ["mldsa65:", "mldsa65-presence:"] where text.hasPrefix(prefix) {
        guard let handle = Data(base64Encoded: String(text.dropFirst(prefix.count))) else {
            throw Failure(description: "\(path): not a handle")
        }
        let context = LAContext()
        // The system says "<this program> is trying to <reason>".
        context.localizedReason = reason ?? "sign with this machine's key"
        return try SecureEnclave.MLDSA65.PrivateKey(dataRepresentation: handle, authenticationContext: context)
    }
    return nil
}

func run(_ args: [String]) throws {
    guard SecureEnclave.isAvailable else { throw Failure(description: "this machine has no Secure Enclave") }
    switch args.first {
    case "make-key" where (args.count == 2 || (args.count == 3 && args[2] == "presence")) && args[1] == "mldsa65":
        guard #available(macOS 26.0, *) else { throw Failure(description: "an ML-DSA key needs macOS 26 or later") }
        // `presence`: the enclave signs with it only once its holder has touched the sensor,
        // at each signature; a finger enrolled later does too.
        let presence = args.count == 3
        let key: SecureEnclave.MLDSA65.PrivateKey
        if presence {
            var error: Unmanaged<CFError>?
            guard let access = SecAccessControlCreateWithFlags(
                nil, kSecAttrAccessibleWhenUnlockedThisDeviceOnly, [.privateKeyUsage, .biometryAny], &error)
            else { throw Failure(description: "no access control: \(String(describing: error?.takeRetainedValue()))") }
            key = try SecureEnclave.MLDSA65.PrivateKey(accessControl: access)
        } else {
            key = try SecureEnclave.MLDSA65.PrivateKey()
        }
        let json = [
            "handle": (presence ? "mldsa65-presence:" : "mldsa65:") + key.dataRepresentation.base64EncodedString(),
            "public": "mldsa65 " + key.publicKey.rawRepresentation.base64EncodedString(),
        ]
        output(try JSONSerialization.data(withJSONObject: json, options: [.sortedKeys]) + Data("\n".utf8))
    case "make-key" where args.count == 1:
        let key = try SecureEnclave.P256.Signing.PrivateKey()
        let json = ["handle": key.dataRepresentation.base64EncodedString(), "public": sshPublic(key.publicKey)]
        output(try JSONSerialization.data(withJSONObject: json, options: [.sortedKeys]) + Data("\n".utf8))
    case "sign" where args.count == 2 || args.count == 3:
        if #available(macOS 26.0, *), let key = try postQuantumKey(args[1], reason: args.count == 3 ? args[2] : nil) {
            output(try key.signature(for: input()))
        } else {
            output(try signingKey(args[1]).signature(for: input()).rawRepresentation)
        }
    case "public" where args.count == 2:
        if #available(macOS 26.0, *), let key = try postQuantumKey(args[1]) {
            output(Data(("mldsa65 " + key.publicKey.rawRepresentation.base64EncodedString() + "\n").utf8))
        } else {
            output(Data((sshPublic(try signingKey(args[1]).publicKey) + "\n").utf8))
        }
    case "seal" where args.count == 1:
        let key = try SecureEnclave.P256.KeyAgreement.PrivateKey()
        let once = P256.KeyAgreement.PrivateKey()
        let shared = try once.sharedSecretFromKeyAgreement(with: key.publicKey)
        let oncePublic = once.publicKey.x963Representation
        guard let sealed = try AES.GCM.seal(input(), using: wrapKey(shared, oncePublic)).combined else {
            throw Failure(description: "sealing gave nothing")
        }
        output(magic + sshString(key.dataRepresentation) + sshString(oncePublic) + sshString(sealed))
    case "open" where args.count == 2:
        let p = try parts(try file(args[1]))
        let key = try SecureEnclave.P256.KeyAgreement.PrivateKey(dataRepresentation: p[0])
        let shared = try key.sharedSecretFromKeyAgreement(with: try P256.KeyAgreement.PublicKey(x963Representation: p[1]))
        output(try AES.GCM.open(try AES.GCM.SealedBox(combined: p[2]), using: wrapKey(shared, p[1])))
    default:
        throw Failure(description: "usage: enclave-key make-key [mldsa65 [presence]] | public HANDLE_FILE | sign HANDLE_FILE [REASON] | seal | open SEALED_FILE")
    }
}

do { try run(Array(CommandLine.arguments.dropFirst())) } catch {
    FileHandle.standardError.write(Data("enclave-key: \(error)\n".utf8))
    exit(1)
}
