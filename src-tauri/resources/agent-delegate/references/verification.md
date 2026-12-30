# Verification

Completion is not acceptance.

1. Read the real terminal state: `completed` with a non-empty `final_answer`, or
   `failed` / `cancelled` / `interrupted` with its `error`. A zero process exit
   code alone does not prove the task succeeded (the Gateway already treats
   empty answers and error events as failures).
2. Compare the child's answer with the brief: did it perform the requested
   investigation, cite the actual workspace files/line numbers/nonce, and answer
   the concrete question? Reject generic or ungrounded answers and rework in the
   same session with the missing evidence.
3. Check `identity` evidence: `requested`, `resolved`, `reported` and
   `verification`. The `reported` block comes from the Agent's own protocol
   response, not from the request echo. If `verification` is `mismatch` or the
   requested model was not applied, report it — never present requested settings
   as actual settings.
4. For long answers, paginate `agent_status` (`final_answer_offset`,
   `final_answer_limit`) and reassemble exactly; do not truncate silently.
5. Report the task id, session id, real state, concise answer summary and any
   uncertainty/limitation.
