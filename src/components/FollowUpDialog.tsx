import { useEffect, useState } from "react";
import { Loader2 } from "lucide-react";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";

import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import {
  accountStatus,
  draftFollowUp,
  publishFollowUp,
  type AccountStatus,
  type PublishedFollowUp,
} from "@/lib/ipc";

interface Props {
  meetingId: number;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

/** Review one follow-up, then copy it or publish the pieces the user checks. */
export default function FollowUpDialog({ meetingId, open, onOpenChange }: Props) {
  const [accounts, setAccounts] = useState<AccountStatus | null>(null);
  const [subject, setSubject] = useState("");
  const [body, setBody] = useState("");
  const [emails, setEmails] = useState("");
  const [createDoc, setCreateDoc] = useState(true);
  const [scheduleZoom, setScheduleZoom] = useState(false);
  const [when, setWhen] = useState("");
  const [busy, setBusy] = useState<"draft" | "publish" | "copy" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [published, setPublished] = useState<PublishedFollowUp | null>(null);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    if (!open) return;
    setError(null);
    setPublished(null);
    setCopied(false);
    setBusy("draft");
    accountStatus()
      .then(setAccounts)
      .catch(() => setAccounts(null));
    draftFollowUp(meetingId)
      .then((view) => {
        setSubject(view.subject);
        setBody(view.body);
        setEmails(view.emails.join(", "));
      })
      .catch((e) => setError(String(e)))
      .finally(() => setBusy(null));
  }, [open, meetingId]);

  const emailList = emails
    .split(/[,;\s]+/)
    .map((e) => e.trim())
    .filter(Boolean);

  async function copyDraft() {
    setBusy("copy");
    setError(null);
    try {
      const to = emailList.length ? `To: ${emailList.join(", ")}\n` : "";
      await writeText(`${to}Subject: ${subject}\n\n${body}`);
      setCopied(true);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(null);
    }
  }

  async function publish() {
    setBusy("publish");
    setError(null);
    try {
      const startMs = when ? new Date(when).getTime() : null;
      const result = await publishFollowUp(
        meetingId,
        subject,
        body,
        emailList,
        createDoc && !!accounts?.googleConnected,
        scheduleZoom && !!accounts?.zoomConnected,
        Number.isFinite(startMs) ? startMs : null,
      );
      setPublished(result);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(null);
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-lg">
        <DialogHeader>
          <DialogTitle>Follow up</DialogTitle>
          <DialogDescription>
            Nothing is sent until you publish. Copy stays on this Mac when Google is not connected.
          </DialogDescription>
        </DialogHeader>
        {busy === "draft" ? (
          <div className="flex items-center gap-2 text-sm text-muted-foreground">
            <Loader2 className="size-4 animate-spin" /> Writing the draft…
          </div>
        ) : (
          <div className="space-y-3">
            <Input
              value={subject}
              onChange={(e) => setSubject(e.target.value)}
              placeholder="Subject"
            />
            <Textarea
              value={body}
              onChange={(e) => setBody(e.target.value)}
              rows={8}
              className="text-sm"
            />
            <Input
              value={emails}
              onChange={(e) => setEmails(e.target.value)}
              placeholder="Attendee emails, comma separated"
            />
            <label className="flex items-center gap-2 text-xs">
              <input
                type="checkbox"
                checked={createDoc}
                onChange={(e) => setCreateDoc(e.target.checked)}
                disabled={!accounts?.googleConnected}
              />
              Google Doc of the notes
              {!accounts?.googleConnected && " (connect Google in Settings)"}
            </label>
            <label className="flex items-center gap-2 text-xs">
              <input
                type="checkbox"
                checked={scheduleZoom}
                onChange={(e) => setScheduleZoom(e.target.checked)}
                disabled={!accounts?.zoomConnected}
              />
              Schedule the next Zoom
              {!accounts?.zoomConnected && " (connect Zoom in Settings)"}
            </label>
            {scheduleZoom && (
              <Input type="datetime-local" value={when} onChange={(e) => setWhen(e.target.value)} />
            )}
            {error && <p className="text-xs text-destructive">{error}</p>}
            {published && (
              <div className="space-y-1 text-xs text-muted-foreground">
                {published.gmailDraftId && <p>Gmail draft created. Send it from Gmail.</p>}
                {published.docUrl && (
                  <p>
                    Doc: <span className="text-foreground">{published.docUrl}</span>
                  </p>
                )}
                {published.zoomJoinUrl && (
                  <p>
                    Next call: <span className="text-foreground">{published.zoomJoinUrl}</span>
                  </p>
                )}
              </div>
            )}
            <div className="flex justify-end gap-2">
              <Button size="sm" variant="outline" disabled={busy !== null} onClick={copyDraft}>
                {copied ? "Copied" : "Copy email"}
              </Button>
              <Button
                size="sm"
                disabled={busy !== null || (!accounts?.googleConnected && !accounts?.zoomConnected)}
                onClick={publish}
              >
                {busy === "publish" ? <Loader2 className="animate-spin" /> : "Publish"}
              </Button>
            </div>
          </div>
        )}
      </DialogContent>
    </Dialog>
  );
}
