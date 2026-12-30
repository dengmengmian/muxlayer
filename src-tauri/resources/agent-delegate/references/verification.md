# Verification and Acceptance

Completion is not acceptance. The Gateway reports facts (state, answer,
`changes`, events, identity); the delegating agent owns business acceptance.

1. Read `agent_result` (or paginated `agent_status`) for the real state and
   error. `completed` with an answer does not prove the change is correct.
2. Read `agent_changes` (files with status/additions/deletions, untracked list,
   base commit, bounded diff). Check the actual files in the workspace.
   Pre-existing uncommitted changes are excluded when unchanged; `base_dirty`
   and `note` explain attribution limits.
3. Independently run or confirm the relevant tests/build commands; record the
   command and exit code. Do not trust only the child's claim that tests pass.
4. Verify identity (model/provider/verification) when the user specified one;
   never claim a model was used when identity evidence says otherwise.
5. On failure: `agent_continue` on the same session with the exact failure
   evidence, then re-verify. Report unresolved failures honestly.
6. Only report PASS when the required files/changes/tests were verified.
