// The tamale factory (docs/factory.md): a factory's board (`{"t":"factory"}`), a dev's word on
// where it is with its ticket (`{"t":"dev"}`), what a page asks of the board
// (`{"t":"factory_op","seq":N,...}`) and the factory's replies. The types are core/src/wire.rs's
// `Factory`, `Ticket`, `Review`, `Asked`, `FactoryDev` and `Dev`; what the board asks and how it
// sorts its columns follow the web page's (web/src/board.rs, web/src/ui/factory.rs).
//
// Decoding is lenient, as for the other messages: missing fields get defaults and unknown ones
// are ignored.

import Foundation

/// Decodes `key` if it's there and of the right type, else `fallback`.
private extension KeyedDecodingContainer {
    func get<T: Decodable>(_ key: Key, _ fallback: T) -> T {
        (try? decodeIfPresent(T.self, forKey: key)) ?? fallback
    }
}

// MARK: - The board

/// A factory's board: its tickets, the devs it hands them to, and the dev sessions it could
/// take on.
public struct Factory: Codable, Equatable, Sendable {
    public var tickets: [Ticket]
    public var devs: [FactoryDev]
    /// Dev sessions running that aren't on the board yet.
    public var available: [FactoryDev]
    /// Why devs on other machines can't be reached, if they can't.
    public var problem: String?
    /// Tickets taken off the board, the latest to go first.
    public var trash: [Ticket]
    /// The machine the factory runs on: the one its board is for.
    public var host: String

    public init(tickets: [Ticket] = [], devs: [FactoryDev] = [], available: [FactoryDev] = [],
                problem: String? = nil, trash: [Ticket] = [], host: String = "") {
        self.tickets = tickets
        self.devs = devs
        self.available = available
        self.problem = problem
        self.trash = trash
        self.host = host
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        tickets = c.get(.tickets, [])
        devs = c.get(.devs, [])
        available = c.get(.available, [])
        problem = c.get(.problem, nil as String?)
        trash = c.get(.trash, [])
        host = c.get(.host, "")
    }

    public func ticket(_ id: String) -> Ticket? { tickets.first { $0.id == id } }
    public func dev(_ id: String) -> FactoryDev? { devs.first { $0.id == id } }

    /// How many tickets have `status`.
    public func count(_ status: String) -> Int { tickets.filter { $0.status == status }.count }

    /// The tickets with these statuses, in the order of the statuses and then newest first;
    /// the backlog in the order it was written, as the web board has them.
    public func column(_ statuses: [String]) -> [Ticket] {
        var out: [Ticket] = []
        for status in statuses {
            out += tickets.filter { $0.status == status }.sorted {
                ($0.updated, $0.created) > ($1.updated, $1.created)
            }
        }
        if statuses == ["backlog"] { out.sort { $0.created < $1.created } }
        return out
    }

    /// The repositories the board's tickets are for, by name, and last the tickets with none:
    /// the order every section has them in, as on the web board.
    public func repos() -> [BoardRepo] {
        let keys = Set(tickets.map(\.repoKey))
        func tail(_ key: String, _ parts: Int) -> String {
            key.split(separator: "/").suffix(parts).joined(separator: "/")
        }
        return keys.map { key in
            let short = tail(key, 1)
            let shared = keys.filter { tail($0, 1) == short }.count > 1
            return BoardRepo(id: key, name: key.isEmpty ? "No repository" : tail(key, shared ? 2 : 1))
        }
        .sorted { ($0.id.isEmpty ? 1 : 0, $0.name.lowercased(), $0.id) < ($1.id.isEmpty ? 1 : 0, $1.name.lowercased(), $1.id) }
    }

    /// A section's tickets by the repository they're for, those it has any of.
    public func byRepo(_ statuses: [String]) -> [(repo: BoardRepo, tickets: [Ticket])] {
        let all = column(statuses)
        return repos().compactMap { repo in
            let of = all.filter { $0.repoKey == repo.id }
            return of.isEmpty ? nil : (repo, of)
        }
    }

    /// Devs by the machine they run on: the factory's own first, then the others by name.
    public static func byMachine(_ devs: [FactoryDev], this: String) -> [(host: String, devs: [FactoryDev])] {
        var machines: [(host: String, devs: [FactoryDev])] = []
        for dev in devs {
            if let i = machines.firstIndex(where: { $0.host == dev.host }) {
                machines[i].devs.append(dev)
            } else {
                machines.append((dev.host, [dev]))
            }
        }
        return machines.sorted { a, b in
            (a.host != this ? 1 : 0, a.host) < (b.host != this ? 1 : 0, b.host)
        }
    }
}

/// A repository with tickets on the board.
public struct BoardRepo: Identifiable, Equatable, Sendable {
    /// Its path, written one way however the tickets have it. Empty for the tickets that name
    /// no repository.
    public var id: String
    /// Its folder, with the one that's in where two are called the same.
    public var name: String
}

extension Ticket {
    /// The repository it goes under: the first it names. `~/dev/api/` is `/Users/me/dev/api`,
    /// since a factory's tickets are for its own machine and user.
    var repoKey: String {
        var path = repos.lazy.map { $0.trimmingCharacters(in: .whitespaces) }.first { !$0.isEmpty } ?? ""
        while path.hasSuffix("/") { path.removeLast() }
        for homes in ["/Users/", "/home/"] where path.hasPrefix(homes) {
            let rest = path.dropFirst(homes.count)
            if let slash = rest.firstIndex(of: "/") { return "~" + rest[slash...] }
        }
        return path
    }
}

/// The board's sections on a phone: what each is called and the statuses in it.
public struct BoardColumn: Identifiable, Equatable, Sendable {
    public var id: String
    public var title: String
    public var statuses: [String]
    /// What it says with nothing in it.
    public var empty: String

    public static let all: [BoardColumn] = [
        BoardColumn(id: "backlog", title: "Backlog", statuses: ["backlog"],
                    empty: "Tickets wait here until they're picked up."),
        BoardColumn(id: "progress", title: "In progress", statuses: ["working", "ready"],
                    empty: "Picked up, and being worked."),
        BoardColumn(id: "review", title: "Review", statuses: ["review"],
                    empty: "A dev's work lands here for your go or no go."),
        BoardColumn(id: "shipping", title: "Shipping", statuses: ["shipping"],
                    empty: "Going out on a go."),
        BoardColumn(id: "done", title: "Done", statuses: ["done"], empty: "Shipped."),
        BoardColumn(id: "failed", title: "Failed", statuses: ["failed"],
                    empty: "Nothing failed."),
    ]
}

/// A piece of work on the board.
public struct Ticket: Codable, Equatable, Identifiable, Sendable {
    /// What it's called by, like `T-12`.
    public var id: String
    public var title: String
    public var project: String
    /// The repositories (or directories) it touches.
    public var repos: [String]
    /// `S`, `M`, `L`, or whatever was written.
    public var effort: String
    public var description: String
    /// How it ships once it's a go.
    public var shipPlan: String
    /// What has to be true for it to be done.
    public var acceptance: String
    /// Ships without review: its dev ships by the ship plan as soon as it's done, without
    /// waiting for a go. The review it wrote stays on the ticket.
    public var skipReview: Bool
    /// `backlog`, `ready`, `working`, `review`, `shipping`, `done` or `failed`.
    public var status: String
    /// The dev it's assigned to, by its id on the board; empty if none.
    public var dev: String
    /// Which attempt the dev is on.
    public var round: Int
    /// The latest word on it.
    public var note: String
    /// Unix seconds.
    public var created: Double
    public var updated: Double
    /// When it went in the trash; 0 for one on the board.
    public var trashed: Double
    public var review: Review?

    enum CodingKeys: String, CodingKey {
        case id, title, project, repos, effort, description, acceptance, status, dev, round, note
        case created, updated, trashed, review
        case shipPlan = "ship_plan"
        case skipReview = "skip_review"
    }

    public init(id: String, title: String = "", project: String = "", repos: [String] = [],
                effort: String = "", description: String = "", shipPlan: String = "",
                acceptance: String = "", skipReview: Bool = false, status: String = "backlog",
                dev: String = "", round: Int = 0, note: String = "", created: Double = 0, updated: Double = 0,
                trashed: Double = 0, review: Review? = nil) {
        self.id = id
        self.title = title
        self.project = project
        self.repos = repos
        self.effort = effort
        self.description = description
        self.shipPlan = shipPlan
        self.acceptance = acceptance
        self.skipReview = skipReview
        self.status = status
        self.dev = dev
        self.round = round
        self.note = note
        self.created = created
        self.updated = updated
        self.trashed = trashed
        self.review = review
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = c.get(.id, "")
        title = c.get(.title, "")
        project = c.get(.project, "")
        repos = c.get(.repos, [])
        effort = c.get(.effort, "")
        description = c.get(.description, "")
        shipPlan = c.get(.shipPlan, "")
        acceptance = c.get(.acceptance, "")
        skipReview = c.get(.skipReview, false)
        status = c.get(.status, "")
        dev = c.get(.dev, "")
        round = c.get(.round, 0)
        note = c.get(.note, "")
        created = c.get(.created, 0)
        updated = c.get(.updated, 0)
        trashed = c.get(.trashed, 0)
        review = c.get(.review, nil as Review?)
    }

    /// What the status is called on a card.
    public static func label(_ status: String) -> String {
        switch status {
        case "review": "your verdict"
        default: status
        }
    }

    /// Moved by hand rather than by its dev.
    public var byHand: Bool { ["backlog", "ready", "done", "failed"].contains(status) }

    /// Not started: the form can change it.
    public var editable: Bool { status == "backlog" || status == "ready" }

    /// The repository its dev works in: the first it names.
    public var firstRepo: String? {
        repos.map { $0.trimmingCharacters(in: .whitespaces) }.first { !$0.isEmpty }
    }

    /// Start has nowhere to send it: no dev, and no repository to find or start one in.
    public var noOne: Bool { dev.isEmpty && firstRepo == nil }

    /// What the dev picker says with no dev picked, and what Start will do.
    public var startHint: (nobody: String, hint: String) {
        if !dev.isEmpty { return ("No dev yet", "Send it to its dev, which starts on it") }
        if let repo = firstRepo {
            return ("A dev in \(repo)", "Give it to the dev in \(repo), starting one there if there's none")
        }
        return ("No dev yet", "Give it to a dev first, or say which repository it's for")
    }
}

/// What a dev put up for a go or a no go.
public struct Review: Codable, Equatable, Sendable {
    public var round: Int
    public var headline: String
    /// The review as the dev wrote it.
    public var md: String
    /// As a page shows it, with its artifacts as placeholders to ask this session for.
    public var html: String
    public var branch: String
    /// Whether the change can be read on the factory's machine.
    public var code: Bool
    public var asked: [Asked]
    /// The no goes so far, oldest first.
    public var feedback: [String]

    public init(round: Int = 0, headline: String = "", md: String = "", html: String = "", branch: String = "",
                code: Bool = false, asked: [Asked] = [], feedback: [String] = []) {
        self.round = round
        self.headline = headline
        self.md = md
        self.html = html
        self.branch = branch
        self.code = code
        self.asked = asked
        self.feedback = feedback
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        round = c.get(.round, 0)
        headline = c.get(.headline, "")
        md = c.get(.md, "")
        html = c.get(.html, "")
        branch = c.get(.branch, "")
        code = c.get(.code, false)
        asked = c.get(.asked, [])
        feedback = c.get(.feedback, [])
    }

    /// The markdown to show, and the artifacts its markers stand for (asked of the factory's
    /// session by id). From the page's HTML, which has the artifacts registered; the raw
    /// markdown otherwise.
    public var prose: (markdown: String, artifacts: [ArtifactBlock]) {
        if !html.isEmpty { return HTMLText.markdown(from: html) }
        return (md, [])
    }
}

/// A question put to a dev about its review.
public struct Asked: Codable, Equatable, Sendable {
    public var question: String
    /// nil until it has answered.
    public var answer: String?
    /// The answer as a page shows it.
    public var html: String
    public var error: Bool

    public init(question: String, answer: String? = nil, html: String = "", error: Bool = false) {
        self.question = question
        self.answer = answer
        self.html = html
        self.error = error
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        question = c.get(.question, "")
        answer = c.get(.answer, nil as String?)
        html = c.get(.html, "")
        error = c.get(.error, false)
    }

    /// The answer's markdown and its artifacts, as a review's `prose` has them.
    public var prose: (markdown: String, artifacts: [ArtifactBlock]) {
        if !html.isEmpty { return HTMLText.markdown(from: html) }
        return (answer ?? "", [])
    }
}

/// A dev on the board, or one that could be.
public struct FactoryDev: Codable, Equatable, Identifiable, Sendable {
    /// What the board calls it by, like `dev-2`; for one not on it yet, its session's short id.
    public var id: String
    public var name: String
    public var host: String
    public var cwd: String
    public var model: String
    /// `working`, `approval`, `idle`, `offline` or `signin`.
    public var state: String
    /// What it's doing now, while it works.
    public var step: String
    /// The ticket it has, and where it is with it.
    public var ticket: String
    public var phase: String
    /// Whether it runs on the factory's machine.
    public var here: Bool
    /// Whether it isn't running and the factory can start it again.
    public var restart: Bool
    /// Why it can't be reached, if it can't.
    public var problem: String?

    public init(id: String, name: String = "", host: String = "", cwd: String = "", model: String = "",
                state: String = "idle", step: String = "", ticket: String = "", phase: String = "",
                here: Bool = true, restart: Bool = false, problem: String? = nil) {
        self.id = id
        self.name = name
        self.host = host
        self.cwd = cwd
        self.model = model
        self.state = state
        self.step = step
        self.ticket = ticket
        self.phase = phase
        self.here = here
        self.restart = restart
        self.problem = problem
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = c.get(.id, "")
        name = c.get(.name, "")
        host = c.get(.host, "")
        cwd = c.get(.cwd, "")
        model = c.get(.model, "")
        state = c.get(.state, "")
        step = c.get(.step, "")
        ticket = c.get(.ticket, "")
        phase = c.get(.phase, "")
        here = c.get(.here, false)
        restart = c.get(.restart, false)
        problem = c.get(.problem, nil as String?)
    }

    /// What it's up to, in a few words, as the web board says it.
    public var doing: String {
        let ended = ["shipped", "failed", "idle"].contains(phase)
        switch state {
        case "offline": return "can't be reached"
        case "approval": return ticket.isEmpty ? "needs you" : "needs you · \(ticket)"
        case "signin":
            if ticket.isEmpty { return "needs sign-in" }
            return ended ? "needs sign-in · last \(ticket)" : "needs sign-in · \(ticket)"
        default:
            if ticket.isEmpty { return phase.isEmpty || ended ? "free" : "its own work · \(phase)" }
            return ended ? "free · last \(ticket)" : "\(ticket) · \(phase)"
        }
    }

    /// `host:cwd`.
    public var place: String { [host, cwd].filter { !$0.isEmpty }.joined(separator: ":") }
}

// MARK: - A dev's own word

/// Where a dev is with its ticket: what its own page shows above the prompt.
public struct Dev: Codable, Equatable, Sendable {
    /// The ticket's id on the factory's board; empty for work typed into the dev itself.
    public var ticket: String
    public var title: String
    /// `idle`, `working`, `review`, `shipping`, `shipped` or `failed`.
    public var phase: String
    /// 1 for the first worker, one more for each one after a no go.
    public var round: Int
    public var branch: String
    public var worktree: String
    public var base: String
    /// One line on what's up for review, or on how shipping went.
    public var headline: String
    /// The review as the dev wrote it (markdown).
    public var review: String

    public init(ticket: String = "", title: String = "", phase: String = "", round: Int = 0, branch: String = "",
                worktree: String = "", base: String = "", headline: String = "", review: String = "") {
        self.ticket = ticket
        self.title = title
        self.phase = phase
        self.round = round
        self.branch = branch
        self.worktree = worktree
        self.base = base
        self.headline = headline
        self.review = review
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        ticket = c.get(.ticket, "")
        title = c.get(.title, "")
        phase = c.get(.phase, "")
        round = c.get(.round, 0)
        branch = c.get(.branch, "")
        worktree = c.get(.worktree, "")
        base = c.get(.base, "")
        headline = c.get(.headline, "")
        review = c.get(.review, "")
    }

    /// Up for review: the verdict is asked for.
    public var inReview: Bool { phase == "review" }

    /// `T-3 · Rate limits`, or whichever of the two there is.
    public var name: String {
        switch (ticket.isEmpty, title.isEmpty) {
        case (true, _): title
        case (false, true): ticket
        case (false, false): "\(ticket) · \(title)"
        }
    }
}

// MARK: - What the board asks

/// A ticket as its form has it.
public struct TicketDraft: Equatable, Identifiable, Sendable {
    /// The ticket's id; empty for a new one.
    public var id: String
    public var title: String
    public var project: String
    /// One to a line, or with commas between.
    public var repos: String
    public var effort: String
    public var description: String
    public var acceptance: String
    public var shipPlan: String
    /// Ships as soon as its dev is done, without waiting for a go.
    public var skipReview: Bool
    /// Where a new ticket goes: `backlog`, or `ready` (picked up).
    public var status: String

    public init(id: String = "", title: String = "", project: String = "", repos: String = "", effort: String = "",
                description: String = "", acceptance: String = "", shipPlan: String = "", skipReview: Bool = false,
                status: String = "backlog") {
        self.id = id
        self.title = title
        self.project = project
        self.repos = repos
        self.effort = effort
        self.description = description
        self.acceptance = acceptance
        self.shipPlan = shipPlan
        self.skipReview = skipReview
        self.status = status
    }

    public init(_ ticket: Ticket) {
        self.init(id: ticket.id, title: ticket.title, project: ticket.project, repos: ticket.repos.joined(separator: "\n"),
                  effort: ticket.effort, description: ticket.description, acceptance: ticket.acceptance,
                  shipPlan: ticket.shipPlan, skipReview: ticket.skipReview, status: ticket.status)
    }

    public var isNew: Bool { id.isEmpty }

    /// The repositories, as a list.
    public var repoList: [String] {
        repos.split(whereSeparator: { $0 == "\n" || $0 == "," })
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
    }
}

/// One thing a page asks of a factory's board (`Shop::op` in src/factory.rs).
public enum FactoryOp: Equatable, Sendable {
    case move(ticket: String, status: String)
    case assign(ticket: String, dev: String)
    case start(ticket: String)
    case takeBack(ticket: String)
    case verdict(ticket: String, go: Bool, feedback: String)
    case ask(ticket: String, question: String)
    /// Into the trash.
    case delete(ticket: String)
    case restore(ticket: String)
    /// Out of the trash for good.
    case purge(ticket: String)
    case emptyTrash
    /// A new ticket, or a change to one.
    case save(TicketDraft)
    /// A new dev in a repository on the factory's machine.
    case startDev(dir: String)
    /// A dev on the board that isn't running, started again.
    case restartDev(dev: String)
    /// A running dev session taken onto the board.
    case addDev(session: String)
    case removeDev(dev: String)

    public var object: [String: Any] {
        switch self {
        case .move(let ticket, let status): ["op": "move", "ticket": ticket, "status": status]
        case .assign(let ticket, let dev): ["op": "assign", "ticket": ticket, "dev": dev]
        case .start(let ticket): ["op": "start", "ticket": ticket]
        case .takeBack(let ticket): ["op": "take_back", "ticket": ticket]
        case .verdict(let ticket, let go, let feedback):
            ["op": "verdict", "ticket": ticket, "go": go, "feedback": feedback]
        case .ask(let ticket, let question): ["op": "ask", "ticket": ticket, "question": question]
        case .delete(let ticket): ["op": "delete", "ticket": ticket]
        case .restore(let ticket): ["op": "restore", "ticket": ticket]
        case .purge(let ticket): ["op": "purge", "ticket": ticket]
        case .emptyTrash: ["op": "empty_trash"]
        case .save(let draft):
            {
                var o: [String: Any] = [
                    "op": "save", "title": draft.title, "project": draft.project, "repos": draft.repoList,
                    "effort": draft.effort, "description": draft.description, "acceptance": draft.acceptance,
                    "ship_plan": draft.shipPlan, "skip_review": draft.skipReview,
                ]
                // Where it is on the board isn't the form's to say once it's there.
                if draft.isNew { o["status"] = draft.status } else { o["ticket"] = draft.id }
                return o
            }()
        case .startDev(let dir): ["op": "start_dev", "dir": dir]
        case .restartDev(let dev): ["op": "start_dev", "dev": dev]
        case .addDev(let session): ["op": "add_dev", "session": session]
        case .removeDev(let dev): ["op": "remove_dev", "dev": dev]
        }
    }

    /// What it's about, so a button can say it's waiting: `start T-3`, `start_dev dev-1`,
    /// `start_dev ` (a new dev), as the web board keys it.
    public var what: String {
        let o = object
        let target = (o["ticket"] as? String) ?? (o["dev"] as? String) ?? ""
        return "\(o["op"] as? String ?? "") \(target)"
    }
}

/// A factory's answer to a `factory_op`.
public struct FactoryOpReply: Codable, Equatable, Sendable {
    public var seq: Int?
    public var ok: Bool
    /// What was done, when it was.
    public var message: String?
    /// Why it couldn't be, when it wasn't.
    public var error: String?

    public init(seq: Int? = nil, ok: Bool, message: String? = nil, error: String? = nil) {
        self.seq = seq
        self.ok = ok
        self.message = message
        self.error = error
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        seq = c.get(.seq, nil as Int?)
        ok = c.get(.ok, false)
        message = c.get(.message, nil as String?)
        error = c.get(.error, nil as String?)
    }

    /// What was done, or why it couldn't be.
    public var result: Result<String, FactoryOpError> {
        ok ? .success(message ?? "") : .failure(.refused(error ?? "The factory couldn't do that."))
    }
}

public enum FactoryOpError: LocalizedError, Equatable, Sendable {
    /// The factory said no, and why.
    case refused(String)
    case notConnected
    case timedOut

    public var errorDescription: String? {
        switch self {
        case .refused(let why): why
        case .notConnected: "The session isn't connected right now."
        case .timedOut: "tamale didn't answer in time."
        }
    }
}
