import { useCallback, useEffect, useState } from "react";
import { Check, Loader2 } from "lucide-react";
import { check } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";

import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Textarea } from "@/components/ui/textarea";
import {
  accountStatus,
  connectGoogle,
  connectZoom,
  disconnectAccount,
  getSettings,
  listSummaryTemplates,
  openPrivacySettings,
  resetSummaryTemplate,
  saveSummaryTemplate,
  setZoomClientSecret,
  updateSettings,
  type AccountStatus,
  type AppSettings,
  type TemplateInfo,
} from "@/lib/ipc";

/** Templates, vocabulary, Google and Zoom accounts, and the update check. */
export default function AssistantSettings() {
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [templates, setTemplates] = useState<TemplateInfo[]>([]);
  const [selected, setSelected] = useState("General");
  const [body, setBody] = useState("");
  const [accounts, setAccounts] = useState<AccountStatus | null>(null);
  const [zoomSecret, setZoomSecret] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    const [s, t, a] = await Promise.all([
      getSettings().catch(() => null),
      listSummaryTemplates().catch(() => []),
      accountStatus().catch(() => null),
    ]);
    setSettings(s);
    setTemplates(t);
    setAccounts(a);
    const current = t.find((item) => item.name === selected) ?? t[0];
    if (current) {
      setSelected(current.name);
      setBody(current.body);
    }
  }, [selected]);

  useEffect(() => {
    refresh();
    // Load once. Selecting a template should not refetch and clobber an edit.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  function pickTemplate(name: string) {
    setSelected(name);
    const found = templates.find((t) => t.name === name);
    setBody(found?.body ?? "");
    if (settings) {
      const next = { ...settings, activeTemplate: name === "General" ? null : name };
      setSettings(next);
      updateSettings(next).catch((e) => setError(String(e)));
    }
  }

  async function saveBody() {
    setBusy("template");
    setError(null);
    try {
      await saveSummaryTemplate(selected, body);
      await refresh();
      setNotice(`Saved ${selected}.`);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(null);
    }
  }

  async function resetBody() {
    setBusy("reset");
    setError(null);
    try {
      await resetSummaryTemplate(selected);
      const listed = await listSummaryTemplates();
      setTemplates(listed);
      setBody(listed.find((t) => t.name === selected)?.body ?? "");
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(null);
    }
  }

  async function saveVocabulary(value: string) {
    if (!settings) return;
    const next = { ...settings, vocabulary: value };
    setSettings(next);
    await updateSettings(next);
  }

  async function saveClient(field: "googleClientId" | "zoomClientId", value: string) {
    if (!settings) return;
    const next = { ...settings, [field]: value.trim() || null };
    setSettings(next);
    await updateSettings(next);
    setAccounts(await accountStatus());
  }

  async function connect(provider: "google" | "zoom") {
    setBusy(provider);
    setError(null);
    setNotice(null);
    try {
      const email = provider === "google" ? await connectGoogle() : await connectZoom();
      setNotice(`Connected ${email}.`);
      setAccounts(await accountStatus());
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(null);
    }
  }

  async function disconnect(provider: "google" | "zoom") {
    setBusy(provider);
    try {
      await disconnectAccount(provider);
      setAccounts(await accountStatus());
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(null);
    }
  }

  async function saveSecret() {
    setBusy("secret");
    try {
      await setZoomClientSecret(zoomSecret);
      setZoomSecret("");
      setAccounts(await accountStatus());
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(null);
    }
  }

  async function checkUpdate() {
    setBusy("update");
    setError(null);
    setNotice(null);
    try {
      const update = await check();
      if (!update) {
        setNotice("You're on the latest signed release.");
        return;
      }
      await update.downloadAndInstall();
      await relaunch();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(null);
    }
  }

  return (
    <>
      <section className="space-y-3">
        <h2 className="text-sm font-medium text-muted-foreground">Summaries</h2>
        <div className="space-y-3 rounded-xl border bg-card p-4">
          <div className="flex items-center justify-between gap-3">
            <div>
              <div className="text-sm font-medium">Template</div>
              <p className="text-xs text-muted-foreground">
                {"{title}"}, {"{notes}"}, and {"{transcript}"} are filled in. Your notes stay in the
                notes pane.
              </p>
            </div>
            <Select value={selected} onValueChange={pickTemplate}>
              <SelectTrigger className="w-40 bg-background text-sm">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {templates.map((t) => (
                  <SelectItem key={t.name} value={t.name}>
                    {t.name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
          <Textarea
            value={body}
            onChange={(e) => setBody(e.target.value)}
            rows={8}
            spellCheck={false}
            className="font-mono text-xs"
          />
          <div className="flex justify-end gap-2">
            <Button
              size="sm"
              variant="ghost"
              disabled={busy !== null}
              onClick={() => void resetBody()}
            >
              Reset
            </Button>
            <Button size="sm" disabled={busy !== null} onClick={() => void saveBody()}>
              {busy === "template" ? <Loader2 className="animate-spin" /> : "Save template"}
            </Button>
          </div>
          <div className="space-y-1">
            <div className="text-sm font-medium">Vocabulary</div>
            <p className="text-xs text-muted-foreground">
              People, product names, and acronyms. Whisper hears these, and the summary sees them.
            </p>
            <Input
              value={settings?.vocabulary ?? ""}
              onChange={(e) => settings && setSettings({ ...settings, vocabulary: e.target.value })}
              onBlur={(e) => void saveVocabulary(e.target.value)}
              placeholder="LilNotes, Sequoia, Qwen"
            />
          </div>
        </div>
      </section>

      <section className="space-y-3">
        <h2 className="text-sm font-medium text-muted-foreground">Accounts</h2>
        <div className="space-y-4 rounded-xl border bg-card p-4">
          <p className="text-xs text-muted-foreground">
            Optional. Calendar names come from the Mac with no account. Connect Google or Zoom when
            the transcript or the follow-up lives there. Audio stays on this Mac.
          </p>
          <div className="flex items-center justify-between gap-3">
            <div>
              <div className="text-sm font-medium">Calendar access</div>
              <p className="text-xs text-muted-foreground">
                Upcoming meetings and a one-minute reminder.
              </p>
            </div>
            <Button size="sm" variant="outline" onClick={() => openPrivacySettings("calendars")}>
              System Settings
            </Button>
          </div>
          <AccountRow
            name="Google"
            connected={accounts?.googleConnected ?? false}
            email={accounts?.googleEmail ?? null}
            redirect={accounts?.googleRedirect ?? ""}
            clientId={settings?.googleClientId ?? ""}
            busy={busy === "google"}
            onClientId={(value) => void saveClient("googleClientId", value)}
            onConnect={() => void connect("google")}
            onDisconnect={() => void disconnect("google")}
          />
          <AccountRow
            name="Zoom"
            connected={accounts?.zoomConnected ?? false}
            email={accounts?.zoomEmail ?? null}
            redirect={accounts?.zoomRedirect ?? ""}
            clientId={settings?.zoomClientId ?? ""}
            busy={busy === "zoom"}
            secret
            secretSet={accounts?.zoomSecretSet ?? false}
            secretValue={zoomSecret}
            onSecret={setZoomSecret}
            onSaveSecret={() => void saveSecret()}
            onClientId={(value) => void saveClient("zoomClientId", value)}
            onConnect={() => void connect("zoom")}
            onDisconnect={() => void disconnect("zoom")}
          />
        </div>
      </section>

      <section className="space-y-3">
        <h2 className="text-sm font-medium text-muted-foreground">Updates</h2>
        <div className="flex items-center justify-between gap-4 rounded-xl border bg-card p-4">
          <div>
            <div className="text-sm font-medium">Signed releases</div>
            <p className="text-xs text-muted-foreground">
              Checks GitHub and installs only when you confirm. Unsigned builds have nothing to
              install.
            </p>
          </div>
          <Button
            size="sm"
            variant="outline"
            disabled={busy !== null}
            onClick={() => void checkUpdate()}
          >
            {busy === "update" ? <Loader2 className="animate-spin" /> : "Check for updates"}
          </Button>
        </div>
      </section>
      {notice && (
        <p className="flex items-center gap-1.5 text-xs text-muted-foreground">
          <Check className="size-3.5" /> {notice}
        </p>
      )}
      {error && <p className="text-xs text-destructive">{error}</p>}
    </>
  );
}

function AccountRow({
  name,
  connected,
  email,
  redirect,
  clientId,
  busy,
  secret,
  secretSet,
  secretValue,
  onSecret,
  onSaveSecret,
  onClientId,
  onConnect,
  onDisconnect,
}: {
  name: string;
  connected: boolean;
  email: string | null;
  redirect: string;
  clientId: string;
  busy: boolean;
  secret?: boolean;
  secretSet?: boolean;
  secretValue?: string;
  onSecret?: (value: string) => void;
  onSaveSecret?: () => void;
  onClientId: (value: string) => void;
  onConnect: () => void;
  onDisconnect: () => void;
}) {
  return (
    <div className="space-y-2 border-t pt-3">
      <div className="flex items-center justify-between gap-3">
        <div>
          <div className="text-sm font-medium">{name}</div>
          <p className="text-xs text-muted-foreground">
            {connected ? (email ?? "Connected") : "Not connected"}
          </p>
        </div>
        {connected ? (
          <Button size="sm" variant="ghost" disabled={busy} onClick={onDisconnect}>
            Disconnect
          </Button>
        ) : (
          <Button size="sm" disabled={busy} onClick={onConnect}>
            {busy ? <Loader2 className="animate-spin" /> : "Connect"}
          </Button>
        )}
      </div>
      <Input
        defaultValue={clientId}
        key={clientId}
        onBlur={(e) => {
          if (e.target.value !== clientId) onClientId(e.target.value);
        }}
        placeholder={`${name} client id`}
        className="font-mono text-xs"
      />
      {secret && (
        <div className="flex gap-2">
          <Input
            type="password"
            value={secretValue ?? ""}
            onChange={(e) => onSecret?.(e.target.value)}
            placeholder={secretSet ? "Secret saved in Keychain" : "Zoom client secret"}
            className="font-mono text-xs"
          />
          <Button size="sm" variant="outline" onClick={onSaveSecret} disabled={!secretValue}>
            Save
          </Button>
        </div>
      )}
      <p className="text-[11px] text-muted-foreground">Redirect URI: {redirect}</p>
    </div>
  );
}
