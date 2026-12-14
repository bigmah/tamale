// Opens the session list's sealed labels (see `Keys::seal` in core/src/e2e.rs): base64 of a
// 12-byte nonce and AES-256-GCM ciphertext under the key's meta key, bound to the session id
// and the kind of label.

import CryptoKit
import Foundation

public enum SealedError: Error {
    case malformed
    case wrongKey
}

/// What a session's `sealed_label` holds.
public struct SessionLabel: Codable, Equatable, Sendable {
    public var host: String
    public var cwd: String
    public var model: String
    /// Whether it's the tamale chef, which looks after the key's other sessions. The hub
    /// says so in the clear too, but only this can't be forged.
    public var chef: Bool
    /// A dev, which takes tickets; the factory, which hands them out; a worker, which
    /// another session started to carry out a spec (see docs/factory.md).
    public var dev: Bool
    public var factory: Bool
    public var worker: Bool
    /// A standby: what a machine keeps on the hub so that the desktop app on another can
    /// start a session there. It isn't a session, and no list shows it.
    public var standby: Bool

    public init(host: String = "", cwd: String = "", model: String = "", chef: Bool = false,
                dev: Bool = false, factory: Bool = false, worker: Bool = false,
                standby: Bool = false) {
        self.host = host
        self.cwd = cwd
        self.model = model
        self.chef = chef
        self.dev = dev
        self.factory = factory
        self.worker = worker
        self.standby = standby
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        host = try c.decodeIfPresent(String.self, forKey: .host) ?? ""
        cwd = try c.decodeIfPresent(String.self, forKey: .cwd) ?? ""
        model = try c.decodeIfPresent(String.self, forKey: .model) ?? ""
        chef = (try? c.decodeIfPresent(Bool.self, forKey: .chef)) ?? false
        dev = (try? c.decodeIfPresent(Bool.self, forKey: .dev)) ?? false
        factory = (try? c.decodeIfPresent(Bool.self, forKey: .factory)) ?? false
        worker = (try? c.decodeIfPresent(Bool.self, forKey: .worker)) ?? false
        standby = (try? c.decodeIfPresent(Bool.self, forKey: .standby)) ?? false
    }
}

/// What a session's `sealed_status` holds.
public struct SessionTitle: Codable, Equatable, Sendable {
    public var title: String
    public var model: String
    /// Where it stands beyond busy or idle ("T-3 · working", "1 for your verdict"), and
    /// whether that's waiting for the user.
    public var note: String
    public var needs: Bool

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        title = try c.decodeIfPresent(String.self, forKey: .title) ?? ""
        model = try c.decodeIfPresent(String.self, forKey: .model) ?? ""
        note = (try? c.decodeIfPresent(String.self, forKey: .note)) ?? ""
        needs = (try? c.decodeIfPresent(Bool.self, forKey: .needs)) ?? false
    }
}

public enum Sealed {
    /// The plaintext of a label sealed for session `sid`; throws if anything is wrong.
    public static func open(_ sealed: String, key: TamaleKey, sid: String, kind: String) throws -> Data {
        guard let bytes = Data(lenientBase64: sealed), bytes.count >= 12 + 16 else {
            throw SealedError.malformed
        }
        do {
            let box = try AES.GCM.SealedBox(
                nonce: AES.GCM.Nonce(data: bytes.prefix(12)),
                ciphertext: bytes.dropFirst(12).dropLast(16),
                tag: bytes.suffix(16))
            return try AES.GCM.open(
                box, using: SymmetricKey(data: key.meta), authenticating: Data((sid + kind).utf8))
        } catch {
            throw SealedError.wrongKey
        }
    }

    /// Seals as tamale does, for tests and previews.
    public static func seal(_ plain: Data, key: TamaleKey, sid: String, kind: String, nonce: Data? = nil) throws -> String {
        let nonce = try nonce.map { try AES.GCM.Nonce(data: $0) } ?? AES.GCM.Nonce()
        let box = try AES.GCM.seal(
            plain, using: SymmetricKey(data: key.meta), nonce: nonce,
            authenticating: Data((sid + kind).utf8))
        return (Data(nonce) + box.ciphertext + box.tag).base64EncodedString()
    }

    public static func label(_ sealed: String, key: TamaleKey, sid: String) throws -> SessionLabel {
        try JSONDecoder().decode(SessionLabel.self, from: open(sealed, key: key, sid: sid, kind: "label"))
    }

    public static func status(_ sealed: String, key: TamaleKey, sid: String) throws -> SessionTitle {
        try JSONDecoder().decode(SessionTitle.self, from: open(sealed, key: key, sid: sid, kind: "status"))
    }
}
