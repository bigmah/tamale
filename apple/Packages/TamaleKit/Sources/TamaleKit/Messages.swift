// The /web JSON messages (src/web.rs, src/web/diff.rs) the app reads and sends. tamale
// writes them with untyped `json!`, so decoding is lenient: unknown fields are ignored and
// missing ones get defaults. apple/Fixtures/messages has one sample of each, written by
// src/web/fixtures.rs, and the tests decode them all.

import Foundation

// MARK: - Entries

/// One artifact in an assistant entry: where its marker is in `md`, by index.
public struct ArtifactBlock: Codable, Equatable, Hashable, Sendable {
    /// The id tamale serves it by in this process, once its fence has closed.
    public var id: String?
    public var title: String
    /// Whether its closing fence has arrived (else it's still streaming in).
    public var done: Bool
    /// SHA-256 of the document as written: its stable name in the library.
    public var hash: String?

    public init(id: String?, title: String, done: Bool, hash: String?) {
        self.id = id
        self.title = title
        self.done = done
        self.hash = hash
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(String.self, forKey: .id)
        title = try c.decodeIfPresent(String.self, forKey: .title) ?? "Artifact"
        done = try c.decodeIfPresent(Bool.self, forKey: .done) ?? (id != nil)
        hash = try c.decodeIfPresent(String.self, forKey: .hash)
    }
}

public struct Entry: Codable, Equatable, Sendable {
    public enum Kind: String, Codable, Sendable {
        case user, assistant, note, info, error, tool, unknown

        public init(from decoder: Decoder) throws {
            self = Kind(rawValue: try decoder.singleValueContainer().decode(String.self)) ?? .unknown
        }
    }

    public var kind: Kind
    /// user, info, error.
    public var text: String?
    /// assistant, note: what the web page shows.
    public var html: String?
    /// assistant, note: the markdown, with artifact markers (newer tamales).
    public var md: String?
    public var artifacts: [ArtifactBlock]?
    /// tool.
    public var name: String?
    public var summary: String?
    public var description: String?
    /// nil while the tool runs.
    public var output: String?
    public var error: Bool?
    public var cut: Bool?

    public init(kind: Kind, text: String? = nil, html: String? = nil, md: String? = nil,
                artifacts: [ArtifactBlock]? = nil, name: String? = nil, summary: String? = nil,
                description: String? = nil, output: String? = nil, error: Bool? = nil, cut: Bool? = nil) {
        self.kind = kind
        self.text = text
        self.html = html
        self.md = md
        self.artifacts = artifacts
        self.name = name
        self.summary = summary
        self.description = description
        self.output = output
        self.error = error
        self.cut = cut
    }

    /// Whether a tool call is still running.
    public var pending: Bool { kind == .tool && output == nil }

    /// The markdown to show, and the artifacts its markers stand for. From `md` when tamale
    /// sends it, else recovered from `html` (tamales from before `md`).
    public var prose: (markdown: String, artifacts: [ArtifactBlock]) {
        if let md { return (md, artifacts ?? []) }
        return HTMLText.markdown(from: html ?? text ?? "")
    }
}

/// The line that stands for artifact `n` in an entry's `md` (`render::artifact_marker`).
public enum ArtifactMarker {
    public static func line(_ n: Int) -> String { "<!-- artifact \(n) -->" }

    /// The artifact index, if `line` is a marker.
    public static func index(_ line: Substring) -> Int? {
        let t = line.trimmingCharacters(in: .whitespaces)
        guard t.hasPrefix("<!-- artifact "), t.hasSuffix(" -->") else { return nil }
        return Int(t.dropFirst("<!-- artifact ".count).dropLast(" -->".count))
    }
}

// MARK: - Status and approval

public struct SessionStatus: Codable, Equatable, Sendable {
    public var project: String
    public var cwd: String
    public var dirs: [String]
    public var model: String
    public var backend: String
    public var signedIn: Bool
    public var mode: String
    public var effort: String?
    public var thinking: String
    public var running: Bool
    public var compacting: Bool
    /// Unix seconds when the current run began.
    public var since: Double?
    /// Unix seconds when the run's current step began (a model request, a tool call, a wait).
    public var stepSince: Double?
    /// What the run is doing now: a tool's description, "Thinking", "Writing", …
    public var step: String
    /// think, write, tool, subagent, wait or compact.
    public var stepKind: String
    /// The run's tool calls so far, and its running subagent's.
    public var steps: Int
    public var subSteps: Int
    public var context: Int
    public var window: Int
    public var inputTokens: Int
    public var outputTokens: Int
    public var cost: Double
    public var costPartial: Bool
    public var goal: String?
    /// Where the goal stands, as the terminal shows it: "goal 3/20 · 4m", "goal paused 3/20", ….
    public var goalState: String?
    public var queued: [String]
    /// A dev, which takes tickets and sees them through (its `Dev` says how).
    public var dev: Bool
    /// The tamale factory, which hands tickets to devs (its `Factory` is the board).
    public var factory: Bool
    /// What a list calls it, where that isn't its first prompt: a dev is called by its ticket.
    public var listedAs: String
    /// Where it stands in a few words ("T-3 · working", "1 for your verdict · 2 working"),
    /// and whether that's waiting for the user.
    public var note: String
    public var needs: Bool

    enum CodingKeys: String, CodingKey {
        case project, cwd, dirs, model, backend, mode, effort, thinking, running, compacting, since
        case step, steps, context, window, cost, goal, queued, dev, factory, note, needs
        case listedAs = "listed_as"
        case stepSince = "step_since", stepKind = "step_kind", subSteps = "sub_steps"
        case signedIn = "signed_in", inputTokens = "input_tokens", outputTokens = "output_tokens"
        case costPartial = "cost_partial", goalState = "goal_state"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        func get<T: Decodable>(_ key: CodingKeys, _ fallback: T) -> T {
            (try? c.decodeIfPresent(T.self, forKey: key)) ?? fallback
        }
        project = get(.project, "")
        cwd = get(.cwd, "")
        dirs = get(.dirs, [])
        model = get(.model, "")
        backend = get(.backend, "")
        signedIn = get(.signedIn, false)
        mode = get(.mode, "")
        effort = get(.effort, nil as String?)
        thinking = get(.thinking, "")
        running = get(.running, false)
        compacting = get(.compacting, false)
        since = get(.since, nil as Double?)
        stepSince = get(.stepSince, nil as Double?)
        step = get(.step, "")
        stepKind = get(.stepKind, "think")
        steps = get(.steps, 0)
        subSteps = get(.subSteps, 0)
        context = get(.context, 0)
        window = get(.window, 0)
        inputTokens = get(.inputTokens, 0)
        outputTokens = get(.outputTokens, 0)
        cost = get(.cost, 0)
        costPartial = get(.costPartial, false)
        goal = get(.goal, nil as String?)
        goalState = get(.goalState, nil as String?)
        queued = get(.queued, [])
        dev = get(.dev, false)
        factory = get(.factory, false)
        listedAs = get(.listedAs, "")
        note = get(.note, "")
        needs = get(.needs, false)
    }

    public var busy: Bool { running || compacting }

    /// After this many seconds on one step, the app says what the run is waiting on.
    public static let longStep = 180

    /// Why a step that has run for `seconds` (written as `elapsed`) is still going, once
    /// that's long; nil before. The same notes as the web UI and the terminal.
    public func longStepNote(seconds: Int, elapsed: String) -> String? {
        guard seconds >= Self.longStep else { return nil }
        switch stepKind {
        case "think":
            return "No output from the model for \(elapsed). It may be reasoning through a big step; interrupt it if it looks stuck."
        case "subagent":
            let soFar = subSteps == 0 ? "" : " (\(subSteps) step\(subSteps == 1 ? "" : "s") so far)"
            return "The subagent has been on its own for \(elapsed)\(soFar). Only its final report goes back to the agent."
        case "tool":
            return "This step has been running for \(elapsed). Its output shows up when it finishes."
        case "wait":
            return "Waiting on you for \(elapsed). The run is paused until you answer."
        default:
            return nil
        }
    }
}

public struct Approval: Codable, Equatable, Sendable {
    public var name: String
    public var summary: String
    public var description: String
    /// Rules "always" would add; empty when it isn't offered.
    public var always: [String]

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? ""
        summary = try c.decodeIfPresent(String.self, forKey: .summary) ?? ""
        description = try c.decodeIfPresent(String.self, forKey: .description) ?? ""
        always = try c.decodeIfPresent([String].self, forKey: .always) ?? []
    }
}

// MARK: - Questions

/// The agent's `ask_user` questions (src/tools/ask.rs), waiting for answers.
public struct QuestionSet: Codable, Equatable, Hashable, Sendable {
    public struct Option: Codable, Equatable, Hashable, Sendable {
        public var label: String
        public var description: String

        public init(label: String, description: String = "") {
            self.label = label
            self.description = description
        }

        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            label = try c.decodeIfPresent(String.self, forKey: .label) ?? ""
            description = try c.decodeIfPresent(String.self, forKey: .description) ?? ""
        }
    }

    public struct Question: Codable, Equatable, Hashable, Sendable {
        public var question: String
        /// A very short label, for the question tabs.
        public var header: String
        public var options: [Option]
        public var multiSelect: Bool

        enum CodingKeys: String, CodingKey {
            case question, header, options
            case multiSelect = "multi_select"
        }

        public init(question: String, header: String = "", options: [Option], multiSelect: Bool = false) {
            self.question = question
            self.header = header
            self.options = options
            self.multiSelect = multiSelect
        }

        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            question = try c.decodeIfPresent(String.self, forKey: .question) ?? ""
            header = try c.decodeIfPresent(String.self, forKey: .header) ?? ""
            options = try c.decodeIfPresent([Option].self, forKey: .options) ?? []
            multiSelect = try c.decodeIfPresent(Bool.self, forKey: .multiSelect) ?? false
        }
    }

    /// The model's label for the step, e.g. "Ask how to fix login".
    public var description: String
    public var questions: [Question]

    public init(description: String, questions: [Question]) {
        self.description = description
        self.questions = questions
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        description = try c.decodeIfPresent(String.self, forKey: .description) ?? ""
        questions = try c.decodeIfPresent([Question].self, forKey: .questions) ?? []
    }
}

/// The answer to one question: the labels picked, and what was typed instead or as well.
public struct QuestionAnswer: Equatable, Sendable {
    public var chosen: [String]
    public var other: String

    public init(chosen: [String] = [], other: String = "") {
        self.chosen = chosen
        self.other = other
    }

    public var isEmpty: Bool {
        chosen.isEmpty && other.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var object: [String: Any] {
        var object: [String: Any] = ["chosen": chosen]
        let other = other.trimmingCharacters(in: .whitespacesAndNewlines)
        if !other.isEmpty { object["other"] = other }
        return object
    }
}

// MARK: - Artifacts

public struct ArtifactReply: Codable, Equatable, Sendable {
    public var id: String
    /// The page as tamale serves it (with its fit and resizer scripts), or nil if it's gone.
    public var html: String?
    public var hash: String?
}

public struct Gallery: Codable, Equatable, Sendable {
    public struct Item: Codable, Equatable, Hashable, Sendable {
        public var title: String
        public var file: String
        public var modified: Double
        public var hash: String?
        /// `/artifact/<id>`.
        public var url: String

        public var id: String { url.hasPrefix("/artifact/") ? String(url.dropFirst("/artifact/".count)) : url }
    }

    public struct SessionGroup: Codable, Equatable, Sendable {
        public var current: Bool
        public var title: String
        public var updated: Double
        public var items: [Item]
    }

    public var sessions: [SessionGroup]
    public var seq: Int?
}

// MARK: - Messages

public enum Incoming: Equatable, Sendable {
    case entries(from: Int, items: [Entry])
    case status(SessionStatus?)
    case approval(Approval?)
    case question(QuestionSet?)
    case artifact(ArtifactReply)
    case artifacts(Gallery)
    /// The size of the entries about to arrive, in bytes.
    case loading(bytes: Int)
    /// A page of history from before `before`.
    case older(before: Int, from: Int, items: [Entry])
    case diff(DiffReply)
    /// A factory's board.
    case factory(Factory)
    /// Where a dev is with its ticket.
    case dev(Dev?)
    /// A factory's answer to a `factory_op`, by the `seq` it was asked with.
    case factoryOp(FactoryOpReply)
    case other(String)

    struct Head: Decodable { var t: String }
    struct EntriesBody: Decodable { var from: Int; var items: [Entry] }
    struct StatusBody: Decodable { var status: SessionStatus? }
    struct ApprovalBody: Decodable { var approval: Approval? }
    struct QuestionBody: Decodable { var question: QuestionSet? }
    struct LoadingBody: Decodable { var bytes: Int }
    struct OlderBody: Decodable { var before: Int; var from: Int; var items: [Entry] }
    struct FactoryBody: Decodable { var factory: Factory }
    struct DevBody: Decodable { var dev: Dev? }

    public static func decode(_ text: String) throws -> Incoming {
        let data = Data(text.utf8)
        let d = JSONDecoder()
        let t = try d.decode(Head.self, from: data).t
        switch t {
        case "entries":
            let body = try d.decode(EntriesBody.self, from: data)
            return .entries(from: body.from, items: body.items)
        case "status": return .status(try d.decode(StatusBody.self, from: data).status)
        case "approval": return .approval(try d.decode(ApprovalBody.self, from: data).approval)
        case "question": return .question(try d.decode(QuestionBody.self, from: data).question)
        case "artifact": return .artifact(try d.decode(ArtifactReply.self, from: data))
        case "artifacts": return .artifacts(try d.decode(Gallery.self, from: data))
        case "loading": return .loading(bytes: try d.decode(LoadingBody.self, from: data).bytes)
        case "older":
            let body = try d.decode(OlderBody.self, from: data)
            return .older(before: body.before, from: body.from, items: body.items)
        case "diff": return .diff(try d.decode(DiffReply.self, from: data))
        case "factory": return .factory(try d.decode(FactoryBody.self, from: data).factory)
        case "dev": return .dev(try d.decode(DevBody.self, from: data).dev)
        case "factory_op": return .factoryOp(try d.decode(FactoryOpReply.self, from: data))
        default: return .other(t)
        }
    }
}

public enum ApprovalChoice: String, Sendable {
    case yes, always, no
}

public enum Outgoing: Equatable, Sendable {
    case send(String)
    case interrupt
    case approve(ApprovalChoice, reason: String?)
    /// One answer per question of the pending `QuestionSet`.
    case answer([QuestionAnswer])
    case artifact(id: String)
    case artifacts(seq: Int)
    /// Asks for the page of history before this entry.
    case older(before: Int)
    /// Asks for the session's uncommitted changes.
    case diff(seq: Int)
    /// Ends the session, as `tamale kill` would on its machine; it stays saved there.
    case close
    /// Asks a factory's board for something; the reply comes as `factory_op` with `seq`.
    case factoryOp(seq: Int, FactoryOp)
    /// A dev's own verdict on what it put up for review, as its page's card sends it.
    case verdict(go: Bool, feedback: String)

    public var json: String {
        var object: [String: Any]
        switch self {
        case .send(let text): object = ["t": "send", "text": text]
        case .interrupt: object = ["t": "interrupt"]
        case .approve(let choice, let reason):
            object = ["t": "approve", "choice": choice.rawValue]
            if let reason, !reason.trimmingCharacters(in: .whitespaces).isEmpty { object["reason"] = reason }
        case .answer(let answers): object = ["t": "answer", "answers": answers.map(\.object)]
        case .artifact(let id): object = ["t": "artifact", "id": id]
        case .artifacts(let seq): object = ["t": "artifacts", "seq": seq]
        case .older(let before): object = ["t": "older", "before": before]
        case .diff(let seq): object = ["t": "diff", "seq": seq]
        case .close: object = ["t": "close"]
        case .factoryOp(let seq, let op):
            object = op.object
            object["t"] = "factory_op"
            object["seq"] = seq
        case .verdict(let go, let feedback): object = ["t": "verdict", "go": go, "feedback": feedback]
        }
        let data = try! JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])
        return String(decoding: data, as: UTF8.self)
    }
}

// MARK: - Prompts

public enum Prompts {
    /// What the composer's artifact button sends.
    public static let artifact = "Can you generate an artifact for this?"

    /// What the web UI's Revise button starts the prompt with.
    public static func revise(title: String) -> String { "Revise the \"\(title)\" artifact: " }

    /// The gallery's form, for an artifact from an earlier session.
    public static func reviseSaved(title: String, file: String) -> String {
        "Revise the \"\(title)\" artifact from an earlier session (saved at \(file); read it first): "
    }
}
