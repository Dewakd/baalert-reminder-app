import { type FormEvent, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Check } from "lucide-react";
import "./Habits.css";

export type Habit = {
  id: string;
  name: string;
  remindEnabled: boolean;
  remindAt: string;
  followUpMinutes: number;
  doneToday: boolean;
  remindersToday: number;
  streak: number;
  totalDays: number;
  week: { date: string; done: boolean }[];
};

const FOLLOW_UP_OPTIONS = [1, 5, 10, 15, 30, 60];

function count(value: number, unit: string) {
  return `${value} ${unit}${value === 1 ? "" : "s"}`;
}

/** Reads "HH:MM" and "YYYY-MM-DD" as local values, not UTC. */
function timeLabel(time: string) {
  const [hours, minutes] = time.split(":").map(Number);
  return new Date(2000, 0, 1, hours, minutes).toLocaleTimeString([], {
    hour: "numeric",
    minute: "2-digit",
  });
}

function dayLabel(date: string, weekday: "short" | "long") {
  const [year, month, day] = date.split("-").map(Number);
  return new Date(year, month - 1, day).toLocaleDateString("en-US", { weekday });
}

function todayLabel(habit: Habit) {
  if (habit.doneToday) {
    return habit.remindersToday > 0
      ? `Done today after ${count(habit.remindersToday, "reminder")}`
      : "Done today";
  }
  return habit.remindersToday > 0
    ? `Waiting for you · ${count(habit.remindersToday, "reminder")} so far`
    : "Not done yet today";
}

function HabitEditor({
  habit,
  onClose,
  onSaved,
}: {
  habit: Habit | null;
  onClose: () => void;
  onSaved: () => Promise<void>;
}) {
  const [name, setName] = useState(habit?.name ?? "");
  const [remindEnabled, setRemindEnabled] = useState(habit?.remindEnabled ?? true);
  const [remindAt, setRemindAt] = useState(habit?.remindAt ?? "18:00");
  const [followUpMinutes, setFollowUpMinutes] = useState(habit?.followUpMinutes ?? 10);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  async function save(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setError("");
    try {
      await invoke(habit ? "update_habit" : "create_habit", {
        ...(habit ? { id: habit.id } : {}),
        name,
        remindEnabled,
        remindAt,
        followUpMinutes,
      });
      await onSaved();
      onClose();
    } catch (reason) {
      setError(String(reason));
      setBusy(false);
    }
  }

  return (
    <div className="reminder-editor-backdrop" role="presentation">
      <section
        className="reminder-editor"
        role="dialog"
        aria-modal="true"
        aria-labelledby="habit-editor-title"
        onKeyDown={(event) => {
          if (event.key === "Escape" && !busy) onClose();
        }}
      >
        <div className="reminder-editor-header">
          <div>
            <span>{habit ? "Edit habit" : "New habit"}</span>
            <h2 id="habit-editor-title">
              {habit ? "Update this habit" : "What do you want to keep up?"}
            </h2>
          </div>
          <button type="button" aria-label="Close habit editor" title="Close" onClick={onClose}>
            x
          </button>
        </div>

        <form onSubmit={save}>
          <label className="reminder-field">
            <span>Habit</span>
            <input
              autoFocus
              type="text"
              maxLength={48}
              value={name}
              placeholder="Read 10 pages"
              onChange={(event) => setName(event.target.value)}
            />
          </label>

          <div className="habit-remind-row">
            <div>
              <strong>Remind me every day</strong>
              <p>Your pet asks at this time, then keeps asking until it's done.</p>
            </div>
            <label className="compact-toggle" title="Daily reminder">
              <input
                type="checkbox"
                aria-label="Remind me every day"
                checked={remindEnabled}
                onChange={(event) => setRemindEnabled(event.target.checked)}
              />
              <span />
            </label>
          </div>

          <div className="habit-times">
            <label className="reminder-field">
              <span>Time</span>
              <input
                type="time"
                required
                value={remindAt}
                disabled={!remindEnabled}
                onChange={(event) => setRemindAt(event.target.value)}
              />
            </label>
            <label className="reminder-field">
              <span>If I don't track it, ask again after</span>
              <select
                value={followUpMinutes}
                onChange={(event) => setFollowUpMinutes(Number(event.target.value))}
              >
                {FOLLOW_UP_OPTIONS.map((minutes) => (
                  <option value={minutes} key={minutes}>
                    {count(minutes, "minute")}
                  </option>
                ))}
              </select>
            </label>
          </div>
          <p className="habit-hint">
            From the second reminder on, your pet runs around the screen until you answer.
          </p>

          {error && <div className="reminder-error" role="alert">{error}</div>}

          <div className="reminder-editor-actions">
            <button type="button" onClick={onClose} disabled={busy}>
              Cancel
            </button>
            <button
              className="create-reminder-button"
              type="submit"
              disabled={busy || !name.trim()}
            >
              {busy ? "Saving..." : habit ? "Save changes" : "Add habit"}
            </button>
          </div>
        </form>
      </section>
    </div>
  );
}

export default function HabitsPage({
  habits,
  onRefresh,
}: {
  habits: Habit[];
  onRefresh: () => Promise<void>;
}) {
  const [editing, setEditing] = useState<Habit | "new" | null>(null);
  const [confirmingId, setConfirmingId] = useState<string | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [error, setError] = useState("");
  const doneCount = habits.filter((habit) => habit.doneToday).length;

  async function run(habit: Habit, command: string, args: Record<string, unknown> = {}) {
    setBusyId(habit.id);
    setError("");
    try {
      await invoke(command, { id: habit.id, ...args });
      await onRefresh();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusyId(null);
    }
  }

  return (
    <div className="habits-page">
      <section className="reminder-list-section">
        <div className="reminder-section-heading">
          <div>
            <h2>Your habits</h2>
            <p>
              {doneCount} of {habits.length} done today
            </p>
          </div>
          <button
            className="add-reminder-trigger"
            type="button"
            onClick={() => setEditing("new")}
          >
            + Add habit
          </button>
        </div>

        {error && (
          <div className="reminder-error reminder-list-error" role="alert">{error}</div>
        )}

        <div className="reminder-list">
          {habits.length === 0 && (
            <div className="reminder-empty">
              <strong>No habits yet</strong>
              <span>Add one and your pet will help you keep it up.</span>
            </div>
          )}

          {habits.map((habit) => {
            const today = habit.week[habit.week.length - 1];
            const busy = busyId === habit.id;
            return (
              <article className="reminder-item habit-item" key={habit.id}>
                <div className="reminder-item-header">
                  <div>
                    <h3>{habit.name}</h3>
                    <p>{todayLabel(habit)}</p>
                  </div>
                  <button
                    type="button"
                    className="habit-check"
                    aria-pressed={habit.doneToday}
                    disabled={busy}
                    onClick={() =>
                      void run(habit, "set_habit_check", {
                        date: today.date,
                        done: !habit.doneToday,
                      })
                    }
                  >
                    <Check size={15} strokeWidth={3.5} aria-hidden="true" />
                    {habit.doneToday ? "Done" : "Mark done"}
                  </button>
                </div>

                <div className="habit-week">
                  {habit.week.map((day) => (
                    <button
                      type="button"
                      key={day.date}
                      className={day === today ? "today" : ""}
                      aria-pressed={day.done}
                      aria-label={`${dayLabel(day.date, "long")}${day === today ? ", today" : ""}`}
                      title={day.done ? "Done. Click to undo" : "Click to mark as done"}
                      disabled={busy}
                      onClick={() =>
                        void run(habit, "set_habit_check", { date: day.date, done: !day.done })
                      }
                    >
                      <span>{dayLabel(day.date, "short")}</span>
                      <i>{day.done && <Check size={14} strokeWidth={4} aria-hidden="true" />}</i>
                    </button>
                  ))}
                </div>

                <div className="reminder-item-footer">
                  <div className="reminder-schedule">
                    <strong>{count(habit.streak, "day")} in a row</strong>
                    <span>{count(habit.totalDays, "day")} tracked</span>
                    <small>
                      {habit.remindEnabled
                        ? `Reminds at ${timeLabel(habit.remindAt)}`
                        : "No daily reminder"}
                    </small>
                  </div>
                  {confirmingId === habit.id ? (
                    <div className="reminder-actions">
                      <button type="button" onClick={() => setConfirmingId(null)}>
                        Keep
                      </button>
                      <button
                        type="button"
                        className="habit-delete-confirm"
                        disabled={busy}
                        onClick={() => void run(habit, "delete_habit")}
                      >
                        Delete with history
                      </button>
                    </div>
                  ) : (
                    <div className="reminder-actions">
                      <button type="button" onClick={() => setEditing(habit)}>
                        Edit
                      </button>
                      <button
                        type="button"
                        disabled={busy || habit.doneToday}
                        title={habit.doneToday ? "Already done today" : "Show the next reminder now"}
                        onClick={() => void run(habit, "remind_habit_now")}
                      >
                        Remind now
                      </button>
                      <button
                        type="button"
                        className="delete-reminder-button"
                        aria-label={`Delete ${habit.name}`}
                        title="Delete habit"
                        onClick={() => setConfirmingId(habit.id)}
                      >
                        x
                      </button>
                    </div>
                  )}
                </div>
              </article>
            );
          })}
        </div>
      </section>

      {editing && (
        <HabitEditor
          habit={editing === "new" ? null : editing}
          onClose={() => setEditing(null)}
          onSaved={onRefresh}
        />
      )}
    </div>
  );
}
