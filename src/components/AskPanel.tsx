import { useState } from "react";
import { Loader2 } from "lucide-react";

import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { askCustomer, askMeeting, type AskAnswer } from "@/lib/ipc";

interface Props {
  meetingId?: number;
  customerId?: number;
  /** Seek this meeting's player, or open another meeting at a timestamp. */
  onCite?: (meetingId: number | null, startMs: number | null) => void;
}

/** Local question box. Answers cite a timestamp or a meeting id. */
export default function AskPanel({ meetingId, customerId, onCite }: Props) {
  const [question, setQuestion] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [answer, setAnswer] = useState<AskAnswer | null>(null);

  async function ask() {
    const q = question.trim();
    if (!q) return;
    setBusy(true);
    setError(null);
    try {
      const result =
        meetingId != null
          ? await askMeeting(meetingId, q)
          : customerId != null
            ? await askCustomer(customerId, q)
            : null;
      if (!result) return;
      setAnswer(result);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="space-y-3 p-4">
      <form
        className="flex gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          ask();
        }}
      >
        <Input
          value={question}
          onChange={(e) => setQuestion(e.target.value)}
          placeholder={meetingId != null ? "Ask about this meeting…" : "Ask about this customer…"}
          className="h-9 bg-card text-sm"
        />
        <Button type="submit" size="sm" disabled={busy || !question.trim()}>
          {busy ? <Loader2 className="animate-spin" /> : "Ask"}
        </Button>
      </form>
      {error && <p className="text-xs text-destructive">{error}</p>}
      {answer && (
        <div className="space-y-2 rounded-lg border bg-card p-3">
          <p className="text-sm leading-relaxed whitespace-pre-wrap text-muted-foreground">
            {answer.answer}
          </p>
          {answer.citations.length > 0 && (
            <div className="flex flex-wrap gap-1.5">
              {answer.citations.map((c, i) => (
                <button
                  key={i}
                  type="button"
                  className="rounded-md bg-secondary px-1.5 py-0.5 text-[11px] text-foreground hover:bg-accent"
                  onClick={() => onCite?.(c.meetingId, c.startMs)}
                >
                  {c.text}
                </button>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
