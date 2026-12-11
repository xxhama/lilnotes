import { useCallback, useEffect, useState, type ReactNode } from "react";
import { Check, Loader2 } from "lucide-react";

import { Button } from "@/components/ui/button";
import { listCustomerTasks, listMeetingTasks, setTaskStatus, type TaskRow } from "@/lib/ipc";

interface Props {
  meetingId?: number;
  customerId?: number;
  /** Seek the meeting player to the quote this task came from. */
  onSeek?: (startMs: number) => void;
  /** Open the meeting a task came from (customer view). */
  onOpenMeeting?: (meetingId: number) => void;
}

function ownerOf(task: TaskRow): string {
  const owner = task.owner?.trim();
  return owner ? owner : "Me";
}

/** Suggested, open, and done tasks for one meeting or one customer. */
export default function TaskList({ meetingId, customerId, onSeek, onOpenMeeting }: Props) {
  const [tasks, setTasks] = useState<TaskRow[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busyId, setBusyId] = useState<number | null>(null);

  const refresh = useCallback(() => {
    const load =
      meetingId != null
        ? listMeetingTasks(meetingId)
        : customerId != null
          ? listCustomerTasks(customerId)
          : Promise.resolve([]);
    load.then(setTasks).catch((e) => setError(String(e)));
  }, [meetingId, customerId]);

  useEffect(() => {
    refresh();
  }, [refresh]);

  const setStatus = async (task: TaskRow, status: "suggested" | "open" | "done") => {
    setBusyId(task.id);
    setError(null);
    try {
      await setTaskStatus(task.id, status);
      refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusyId(null);
    }
  };

  if (tasks === null) {
    return (
      <div className="flex items-center gap-2 p-4 text-xs text-muted-foreground">
        <Loader2 className="size-3.5 animate-spin" /> Loading tasks…
      </div>
    );
  }

  const suggested = tasks.filter((t) => t.status === "suggested");
  const open = tasks.filter((t) => t.status === "open");
  const done = tasks.filter((t) => t.status === "done");

  return (
    <div className="space-y-4 p-4">
      {error && <p className="text-xs text-destructive">{error}</p>}
      {tasks.length === 0 && (
        <p className="text-xs text-muted-foreground">
          No action items yet. They appear here after a summary, as suggestions until you accept
          them.
        </p>
      )}
      <TaskGroup
        title="Suggested"
        tasks={suggested}
        busyId={busyId}
        onSeek={onSeek}
        onOpenMeeting={onOpenMeeting}
        actions={(task) => (
          <>
            <Button size="sm" disabled={busyId === task.id} onClick={() => setStatus(task, "open")}>
              Accept
            </Button>
            <Button
              size="sm"
              variant="ghost"
              disabled={busyId === task.id}
              onClick={() => setStatus(task, "done")}
            >
              Dismiss
            </Button>
          </>
        )}
      />
      <TaskGroup
        title="Open"
        tasks={open}
        busyId={busyId}
        onSeek={onSeek}
        onOpenMeeting={onOpenMeeting}
        actions={(task) => (
          <Button
            size="sm"
            variant="outline"
            disabled={busyId === task.id}
            onClick={() => setStatus(task, "done")}
          >
            <Check /> Done
          </Button>
        )}
      />
      <TaskGroup
        title="Done"
        tasks={done}
        busyId={busyId}
        onSeek={onSeek}
        onOpenMeeting={onOpenMeeting}
        actions={() => null}
      />
    </div>
  );
}

function TaskGroup({
  title,
  tasks,
  busyId,
  onSeek,
  onOpenMeeting,
  actions,
}: {
  title: string;
  tasks: TaskRow[];
  busyId: number | null;
  onSeek?: (startMs: number) => void;
  onOpenMeeting?: (meetingId: number) => void;
  actions: (task: TaskRow) => ReactNode;
}) {
  if (tasks.length === 0) return null;
  return (
    <section className="space-y-2">
      <h3 className="text-xs font-medium text-muted-foreground">
        {title} ({tasks.length})
      </h3>
      <div className="divide-y rounded-lg border bg-card">
        {tasks.map((task) => (
          <div key={task.id} className="space-y-1.5 p-3">
            <div className="flex items-start justify-between gap-3">
              <div className="min-w-0">
                <div className="text-sm font-medium">{task.title}</div>
                <div className="text-[11px] text-muted-foreground">
                  {ownerOf(task)}
                  {task.dueAtMs != null && ` · due ${new Date(task.dueAtMs).toLocaleDateString()}`}
                </div>
              </div>
              <div className="flex shrink-0 items-center gap-1">
                {busyId === task.id && <Loader2 className="size-3.5 animate-spin" />}
                {actions(task)}
              </div>
            </div>
            {onOpenMeeting && task.sourceMeetingId != null && (
              <button
                type="button"
                className="text-[11px] text-muted-foreground hover:text-foreground"
                onClick={() => onOpenMeeting(task.sourceMeetingId!)}
              >
                Open meeting
              </button>
            )}
            {task.snippet && (
              <button
                type="button"
                className="block text-left text-xs text-muted-foreground hover:text-foreground"
                onClick={() => task.sourceStartMs != null && onSeek?.(task.sourceStartMs)}
              >
                “{task.snippet}”
              </button>
            )}
          </div>
        ))}
      </div>
    </section>
  );
}
