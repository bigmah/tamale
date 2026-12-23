import Foundation
import XCTest

@testable import TamaleKit

final class FactoryTests: XCTestCase {
    func message(_ name: String) throws -> Incoming {
        try Incoming.decode(fixtureText("messages/\(name)"))
    }

    func board() throws -> Factory {
        guard case .factory(let factory) = try message("factory.json") else {
            XCTFail("not a board")
            return Factory()
        }
        return factory
    }

    func testTheBoardDecodes() throws {
        let factory = try board()
        XCTAssertEqual(factory.host, "studio")
        XCTAssertEqual(factory.tickets.map(\.id), ["T-1", "T-2", "T-3", "T-4", "T-5", "T-6"])
        XCTAssertEqual(factory.tickets.map(\.status), ["backlog", "ready", "working", "review", "done", "failed"])
        let ticket = try XCTUnwrap(factory.ticket("T-4"))
        XCTAssertEqual(ticket.title, "Rate limit search")
        XCTAssertEqual(ticket.repos, ["~/dev/api"])
        XCTAssertEqual(ticket.effort, "M")
        XCTAssertEqual(ticket.shipPlan, "Merge into main and push.")
        XCTAssertEqual(ticket.acceptance, "- It works\n- Tests pass")
        XCTAssertEqual(ticket.dev, "dev-2")
        XCTAssertEqual(ticket.round, 2)
        XCTAssertEqual(ticket.created, 1_700_000_004)
        XCTAssertFalse(ticket.skipReview, "waits for a go unless it says otherwise")
        XCTAssertTrue(try XCTUnwrap(factory.ticket("T-5")).skipReview)

        let review = try XCTUnwrap(ticket.review)
        XCTAssertEqual(review.branch, "tamale/rate-limits")
        XCTAssertTrue(review.code)
        XCTAssertEqual(review.feedback, ["Use a bucket, not a fixed window."])
        XCTAssertEqual(review.asked.map(\.question), ["Why a bucket?", "And across instances?"])
        XCTAssertEqual(review.asked[0].answer, "It **smooths** bursts.")
        XCTAssertTrue(review.asked[0].html.contains("<strong>smooths</strong>"))
        XCTAssertNil(review.asked[1].answer, "still answering")
        // The review's artifact, as the factory's session serves it.
        let prose = review.prose
        XCTAssertTrue(prose.markdown.contains("token bucket per client key"), prose.markdown)
        XCTAssertTrue(prose.markdown.contains(ArtifactMarker.line(0)))
        XCTAssertEqual(prose.artifacts.map(\.id), ["a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0"])
        XCTAssertEqual(prose.artifacts.first?.title, "Rate limits on search")

        XCTAssertEqual(factory.devs.map(\.id), ["dev-1", "dev-2", "dev-3"])
        XCTAssertEqual(factory.devs[0].doing, "T-3 · working")
        XCTAssertEqual(factory.devs[0].step, "Run the tests")
        XCTAssertEqual(factory.devs[0].place, "studio:~/dev/api")
        XCTAssertTrue(factory.devs[0].here)
        XCTAssertEqual(factory.devs[2].doing, "can't be reached")
        XCTAssertEqual(factory.devs[2].problem, "Its machine isn't connected to the hub.")
        XCTAssertFalse(factory.devs[2].here)
        XCTAssertEqual(factory.available.map(\.id), ["4f2a9c1e"])
        XCTAssertEqual(factory.trash.map(\.id), ["T-7"])
        XCTAssertEqual(factory.trash[0].trashed, 1_700_000_500)
    }

    func testABoardMissingFieldsStillDecodes() throws {
        guard case .factory(let factory) = try Incoming.decode(
            #"{"t":"factory","factory":{"tickets":[{"id":"T-1","extra":1}],"devs":[{"id":"dev-1"}],"new":true}}"#)
        else { return XCTFail() }
        XCTAssertEqual(factory.tickets[0].id, "T-1")
        XCTAssertEqual(factory.tickets[0].repos, [])
        XCTAssertFalse(factory.tickets[0].skipReview)
        XCTAssertNil(factory.tickets[0].review)
        XCTAssertEqual(factory.devs[0].doing, "free")
        XCTAssertEqual(factory.trash, [])
    }

    func testColumnsPutWhatNeedsALookFirstAndTheBacklogInTheOrderWritten() {
        func t(_ id: String, _ status: String, _ created: Double, _ updated: Double) -> Ticket {
            Ticket(id: id, status: status, created: created, updated: updated)
        }
        let factory = Factory(tickets: [
            t("T-1", "backlog", 1, 9), t("T-2", "backlog", 2, 2), t("T-3", "ready", 3, 3),
            t("T-4", "working", 4, 4), t("T-5", "failed", 5, 5), t("T-6", "working", 6, 8), t("T-7", "done", 7, 7),
        ])
        func ids(_ name: String) -> [String] {
            factory.column(BoardColumn.all.first { $0.id == name }!.statuses).map(\.id)
        }
        XCTAssertEqual(ids("backlog"), ["T-1", "T-2"])
        XCTAssertEqual(ids("progress"), ["T-6", "T-4", "T-3"])
        XCTAssertEqual(ids("review"), [])
        XCTAssertEqual(ids("failed"), ["T-5"])
        XCTAssertEqual(ids("done"), ["T-7"])
        // Every status has a section.
        for status in ["backlog", "ready", "working", "review", "shipping", "done", "failed"] {
            XCTAssertTrue(BoardColumn.all.contains { $0.statuses.contains(status) }, status)
        }
    }

    func testASectionsTicketsAreTogetherByRepository() {
        func t(_ id: String, _ status: String, _ created: Double, _ repo: String) -> Ticket {
            Ticket(id: id, repos: [repo], status: status, created: created, updated: created)
        }
        let factory = Factory(tickets: [
            t("T-1", "backlog", 1, "~/dev/web"), t("T-2", "backlog", 2, ""),
            t("T-3", "backlog", 3, "/Volumes/SD1/API/"), t("T-4", "backlog", 4, "/Users/me/dev/web/"),
            t("T-5", "ready", 5, "~/dev/web"),
        ])
        func shown(_ factory: Factory, _ statuses: [String]) -> [[String]] {
            factory.byRepo(statuses).map { [$0.repo.name] + $0.tickets.map(\.id) }
        }
        XCTAssertEqual(shown(factory, ["backlog"]),
                       [["API", "T-3"], ["web", "T-1", "T-4"], ["No repository", "T-2"]])
        XCTAssertEqual(shown(factory, ["ready"]), [["web", "T-5"]])
        // Two folders of one name are told apart.
        let twins = Factory(tickets: [t("T-1", "backlog", 1, "~/work/api"), t("T-2", "backlog", 2, "~/play/api")])
        XCTAssertEqual(shown(twins, ["backlog"]), [["play/api", "T-2"], ["work/api", "T-1"]])
    }

    func testDevsByMachineTheFactorysOwnFirst() {
        let devs = [
            FactoryDev(id: "dev-1", host: "studio"), FactoryDev(id: "dev-2", host: "laptop"),
            FactoryDev(id: "dev-3", host: "box"), FactoryDev(id: "dev-4", host: "studio"),
        ]
        let grouped = Factory.byMachine(devs, this: "studio")
        XCTAssertEqual(grouped.map(\.host), ["studio", "box", "laptop"])
        XCTAssertEqual(grouped[0].devs.map(\.id), ["dev-1", "dev-4"])
    }

    func testWhatADevIsUpTo() {
        func doing(_ state: String, _ ticket: String, _ phase: String) -> String {
            FactoryDev(id: "d", state: state, ticket: ticket, phase: phase).doing
        }
        XCTAssertEqual(doing("approval", "T-1", "working"), "needs you · T-1")
        XCTAssertEqual(doing("signin", "T-1", "shipped"), "needs sign-in · last T-1")
        XCTAssertEqual(doing("idle", "", "working"), "its own work · working")
        XCTAssertEqual(doing("idle", "T-2", "shipped"), "free · last T-2")
        XCTAssertEqual(doing("idle", "", ""), "free")
    }

    func testWhereStartSendsATicket() {
        XCTAssertTrue(Ticket(id: "T-1").noOne)
        let inRepo = Ticket(id: "T-1", repos: [" ", " ~/dev/api "])
        XCTAssertEqual(inRepo.firstRepo, "~/dev/api")
        XCTAssertFalse(inRepo.noOne)
        XCTAssertEqual(inRepo.startHint.nobody, "A dev in ~/dev/api")
        XCTAssertEqual(Ticket(id: "T-1", dev: "dev-1").startHint.hint, "Send it to its dev, which starts on it")
    }

    func testADevsWordDecodes() throws {
        guard case .dev(let dev?) = try message("dev.json") else { return XCTFail() }
        XCTAssertEqual(dev.ticket, "T-4")
        XCTAssertEqual(dev.phase, "review")
        XCTAssertTrue(dev.inReview)
        XCTAssertEqual(dev.round, 2)
        XCTAssertEqual(dev.headline, "Search is rate limited per client, with tests.")
        XCTAssertEqual(dev.name, "T-4 · Rate limit search")
        XCTAssertEqual(Dev(title: "Typed in").name, "Typed in")
    }

    func testTheFactorysReplies() throws {
        guard case .factoryOp(let ok) = try message("factory-op.json") else { return XCTFail() }
        XCTAssertEqual(ok.seq, 4)
        XCTAssertEqual(ok.result, .success("T-2 is in ready."))
        guard case .factoryOp(let no) = try message("factory-op-error.json") else { return XCTFail() }
        XCTAssertEqual(no.seq, 5)
        XCTAssertEqual(no.result, .failure(.refused("There's no ticket T-99.")))
        XCTAssertEqual(no.result.failureMessage, "There's no ticket T-99.")
    }

    func testWhatTheBoardAsks() {
        XCTAssertEqual(Outgoing.factoryOp(seq: 3, .move(ticket: "T-2", status: "ready")).json,
                       #"{"op":"move","seq":3,"status":"ready","t":"factory_op","ticket":"T-2"}"#)
        XCTAssertEqual(Outgoing.factoryOp(seq: 1, .start(ticket: "T-2")).json,
                       #"{"op":"start","seq":1,"t":"factory_op","ticket":"T-2"}"#)
        XCTAssertEqual(Outgoing.factoryOp(seq: 1, .verdict(ticket: "T-4", go: false, feedback: "Use a bucket")).json,
                       #"{"feedback":"Use a bucket","go":false,"op":"verdict","seq":1,"t":"factory_op","ticket":"T-4"}"#)
        XCTAssertEqual(Outgoing.factoryOp(seq: 2, .takeBack(ticket: "T-3")).json,
                       #"{"op":"take_back","seq":2,"t":"factory_op","ticket":"T-3"}"#)
        XCTAssertEqual(Outgoing.factoryOp(seq: 2, .emptyTrash).json, #"{"op":"empty_trash","seq":2,"t":"factory_op"}"#)
        XCTAssertEqual(Outgoing.factoryOp(seq: 2, .restartDev(dev: "dev-1")).json,
                       #"{"dev":"dev-1","op":"start_dev","seq":2,"t":"factory_op"}"#)
        XCTAssertEqual(Outgoing.factoryOp(seq: 2, .addDev(session: "4f2a")).json,
                       #"{"op":"add_dev","seq":2,"session":"4f2a","t":"factory_op"}"#)
        XCTAssertEqual(Outgoing.verdict(go: true, feedback: "").json, #"{"feedback":"","go":true,"t":"verdict"}"#)
        XCTAssertEqual(FactoryOp.start(ticket: "T-3").what, "start T-3")
        XCTAssertEqual(FactoryOp.startDev(dir: "~/dev/api").what, "start_dev ")
        XCTAssertEqual(FactoryOp.restartDev(dev: "dev-1").what, "start_dev dev-1")

        // A new ticket says where it goes; a change to one says which.
        let new = TicketDraft(title: "Rate limits", repos: "~/dev/api, ~/dev/web\n\n", status: "ready")
        let asked = FactoryOp.save(new).object
        XCTAssertEqual(asked["op"] as? String, "save")
        XCTAssertEqual(asked["repos"] as? [String], ["~/dev/api", "~/dev/web"])
        XCTAssertEqual(asked["status"] as? String, "ready")
        XCTAssertNil(asked["ticket"])
        let existing = TicketDraft(Ticket(id: "T-3", title: "Rate limits", repos: ["~/dev/api"], status: "ready"))
        let changed = FactoryOp.save(existing).object
        XCTAssertEqual(changed["ticket"] as? String, "T-3")
        XCTAssertEqual(changed["ship_plan"] as? String, "")
        XCTAssertNil(changed["status"])

        // The form says whether it ships without review, and a change keeps what the ticket has.
        XCTAssertEqual(asked["skip_review"] as? Bool, false)
        XCTAssertEqual(changed["skip_review"] as? Bool, false)
        XCTAssertFalse(TicketDraft().skipReview)
        let unreviewed = TicketDraft(Ticket(id: "T-5", title: "Bump the version", skipReview: true, status: "ready"))
        XCTAssertTrue(unreviewed.skipReview)
        XCTAssertEqual(FactoryOp.save(unreviewed).object["skip_review"] as? Bool, true)
        XCTAssertTrue(Outgoing.factoryOp(seq: 1, .save(unreviewed)).json.contains(#""skip_review":true"#))
    }

    @MainActor
    func testTheModelKeepsTheBoardAndTheDev() async throws {
        let model = SessionModel(sid: String(repeating: "0", count: 32))
        XCTAssertNil(model.factory)
        model.apply(try message("factory.json"))
        XCTAssertEqual(model.factory?.tickets.count, 6)
        model.apply(try message("dev.json"))
        XCTAssertEqual(model.dev?.phase, "review")
        // A reply nobody waits for is dropped.
        model.apply(try message("factory-op.json"))
        // With no connection, nothing is asked and it says why.
        let result = await model.factoryOp(.start(ticket: "T-2"))
        XCTAssertEqual(result, .failure(.notConnected))
        XCTAssertFalse(model.factoryBusy("start T-2"))
        XCTAssertFalse(model.verdict(go: true))
    }

    func testStatusSaysDevOrFactory() throws {
        guard case .status(let status?) = try message("status.json") else { return XCTFail() }
        XCTAssertFalse(status.factory)
        XCTAssertFalse(status.dev)
        guard case .status(let factory?) = try Incoming.decode(
            #"{"t":"status","status":{"factory":true,"note":"1 for your verdict","needs":true}}"#)
        else { return XCTFail() }
        XCTAssertTrue(factory.factory)
        XCTAssertEqual(factory.note, "1 for your verdict")
        XCTAssertTrue(factory.needs)
    }

    func testTheHubListSaysWhichIsTheFactoryAndWhichADev() throws {
        let key = TamaleKey(bytes: Data(repeating: 7, count: 32))
        let sid = String(repeating: "a", count: 32)
        let label = try Sealed.seal(Data(#"{"host":"studio","cwd":"~","model":"m","factory":true}"#.utf8),
                                    key: key, sid: sid, kind: "label")
        let status = try Sealed.seal(
            Data(#"{"title":"factory","model":"m","note":"1 for your verdict · 2 working","needs":true}"#.utf8),
            key: key, sid: sid, kind: "status")
        let json = """
        {"sid":"\(sid)","sealed_label":"\(label)","sealed_status":"\(status)","dev":true,"e2e":true}
        """
        let session = try JSONDecoder().decode(HubSession.self, from: Data(json.utf8))
        XCTAssertTrue(session.dev, "the hub's word")
        let shown = session.shownWithNote(with: key)
        // The sealed label is what to go by.
        XCTAssertTrue(shown.shown.label.factory)
        XCTAssertFalse(shown.shown.label.dev)
        XCTAssertEqual(shown.note, "1 for your verdict · 2 working")
        XCTAssertTrue(shown.needs)

        // Unsealed, the hub's flags are all there is.
        let clear = try JSONDecoder().decode(
            HubSession.self, from: Data(#"{"sid":"\#(sid)","dev":true}"#.utf8))
        XCTAssertTrue(clear.shown(with: key).label.dev)
    }
}

extension Result where Failure == FactoryOpError {
    var failureMessage: String? {
        if case .failure(let error) = self { return error.errorDescription }
        return nil
    }
}
