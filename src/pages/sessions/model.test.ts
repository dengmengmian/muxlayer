import { describe, expect, it } from "vitest";
import { item, levelerItem } from "./fixtures";
import {
  groupSessions,
  isDefinitelyNotExecuted,
  mergeFirstPage,
  missingQuestions,
  questionsOf,
  sessionKey,
} from "./model";

const waitingFor = (id: string) => ({
  agent: "codeleveler",
  native_session_id: id,
  namespace: "a",
  reasons: ["approval" as const],
});

describe("session list model", () => {
  it("puts sessions waiting for the user first, even from outside the page", () => {
    const listed = levelerItem({ native_session_id: "listed" });
    const elsewhere = levelerItem({
      native_session_id: "elsewhere",
      title: "Older task",
    });
    const history = item();
    const groups = groupSessions(
      [history, listed],
      [waitingFor("listed"), waitingFor("elsewhere")],
      new Map([[sessionKey(elsewhere), elsewhere]])
    );
    expect(groups.waiting.map((row) => row.native_session_id)).toEqual([
      "listed",
      "elsewhere",
    ]);
    expect(groups.waiting[1].title).toBe("Older task");
    expect(groups.history).toEqual([history]);
  });

  it("keeps an unknown creation visible although it has no session id", () => {
    const groups = groupSessions([], [waitingFor("")], new Map());
    expect(groups.waiting).toHaveLength(1);
  });

  it("only counts a verified status as in progress", () => {
    const recorded = item({ runtime_status: "running" });
    const groups = groupSessions([recorded], [], new Map());
    expect(groups.working).toEqual([]);
  });

  it("refreshes the first page without dropping what was loaded below", () => {
    const rows = ["a", "b", "c"].map((id) => item({ native_session_id: id }));
    const fresh = [item({ native_session_id: "new" }), rows[0]];
    expect(
      mergeFirstPage(rows, fresh, 2).map((row) => row.native_session_id)
    ).toEqual(["new", "a", "b", "c"]);
  });
});

describe("control errors", () => {
  const error = (code: string, detail?: string) =>
    ({ code, message: "", detail }) as never;

  it("treats unrecognised failures as possibly executed", () => {
    expect(isDefinitelyNotExecuted(error("LEVELER_CONFLICT"))).toBe(true);
    expect(isDefinitelyNotExecuted(error("LEVELER_OUTCOME_UNKNOWN"))).toBe(
      false
    );
    expect(isDefinitelyNotExecuted(error("INTERNAL"))).toBe(false);
  });

  it("reads the question numbers from the structured detail only", () => {
    const code = "LEVELER_ANSWER_MISSING";
    expect(missingQuestions(error(code, '{"questions":[0,2]}'))).toEqual([
      0, 2,
    ]);
    expect(missingQuestions(error(code, "question 2 is missing"))).toEqual([]);
  });

  it("turns the older single question into the same shape", () => {
    const [question] = questionsOf({
      request_id: "r",
      question: "Which one?",
      options: ["A"],
      questions: [],
    });
    expect(question).toMatchObject({ question: "Which one?", options: ["A"] });
  });
});
