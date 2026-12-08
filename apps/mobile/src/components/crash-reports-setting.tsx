// "Send crash and error reports": the switch, and exactly what it sends.
// In Settings when signed in, and under Advanced on the sign-in screen, so it
// is always reachable with or without an account. The copy matches what
// electron/crash-report-wire.mjs puts in a report.
import { useState } from "react";
import { haptics } from "../lib/native";
import { readCrashReportsOn, writeCrashReportsOn } from "../lib/crash-reports";

export const CRASH_REPORTS_LABEL = "Send crash and error reports";
export const CRASH_REPORTS_COPY =
  "When Markie crashes or hits an error, it sends the error's type and message, where in Markie's own code it happened, the app version and your phone's system, so the problem gets fixed. It never sends your documents, their text, their names or file paths, or anything about your account.";

export function CrashReportsSetting({ grouped = true }: { grouped?: boolean }) {
  const [on, setOn] = useState(() => readCrashReportsOn());

  const toggle = () => {
    haptics.selection();
    const next = !on;
    // Off takes effect at once: the choice is stored and the waiting reports are deleted.
    if (writeCrashReportsOn(next)) setOn(next);
  };

  const row = (
    <div className="m-group-row">
      <span className="m-group-label m-group-label-wrap" id="m-crash-reports">{CRASH_REPORTS_LABEL}</span>
      <button
        type="button"
        role="switch"
        className="m-switch"
        aria-checked={on}
        aria-labelledby="m-crash-reports"
        onClick={toggle}
      />
    </div>
  );

  return grouped ? (
    <>
      <h2 className="m-group-heading">Privacy</h2>
      <div className="m-group">{row}</div>
      <p className="m-group-footer">{CRASH_REPORTS_COPY}</p>
    </>
  ) : (
    <div className="m-crash-reports-inline">
      {row}
      <p className="m-field-hint">{CRASH_REPORTS_COPY}</p>
    </div>
  );
}
