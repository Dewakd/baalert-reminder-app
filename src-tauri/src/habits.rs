//! Habits, their daily check-ins, and the pet's follow-ups until one is tracked.
//!
//! The first reminder of the day is an ordinary bubble. Closing it asks whether
//! the habit is done. Every later reminder sends the pet running until answered.
use chrono::{Days, Local, NaiveDate, NaiveDateTime, NaiveTime};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};
use tauri::{AppHandle, Emitter, Manager};

const MAX_NAME_CHARS: usize = 48;
/// Keeps two habits set to the same minute from replacing each other's bubble.
const PROMPT_GAP_MILLIS: u64 = 30_000;
const THANKS_SECONDS: u32 = 8;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Habit {
    id: String,
    name: String,
    remind_enabled: bool,
    /// Local time as "HH:MM".
    remind_at: String,
    follow_up_minutes: u32,
    /// A day on which the set time no longer applies, such as the day a habit is
    /// created after its time has already passed.
    #[serde(default)]
    quiet_on: Option<NaiveDate>,
    /// Tracked days, with how many reminders each one took.
    #[serde(default)]
    check_ins: BTreeMap<NaiveDate, u32>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    Remind,
    FollowUp,
    Chase,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum Answer {
    Close,
    Later,
    Track,
}

/// What a habit bubble is asking about. It travels with the bubble, so an answer
/// given after midnight still counts for the day it was asked.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Prompt {
    habit_id: String,
    date: NaiveDate,
    count: u32,
    pub stage: Stage,
}

impl Prompt {
    /// Whether the bubble shows the "I did it" and "Later" buttons.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn asks(&self) -> bool {
        self.stage != Stage::Remind
    }
}

struct Nag {
    date: NaiveDate,
    count: u32,
    next_at: u64,
}

#[derive(Clone, Copy)]
struct Clock {
    millis: u64,
    local: NaiveDateTime,
}

impl Clock {
    fn now() -> Self {
        Self {
            millis: super::current_time_millis(),
            local: Local::now().naive_local(),
        }
    }

    fn today(&self) -> NaiveDate {
        self.local.date()
    }

    fn time_passed(&self, remind_at: &str) -> bool {
        NaiveTime::parse_from_str(remind_at, "%H:%M").is_ok_and(|time| self.local.time() >= time)
    }
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Nothing,
    FollowUp(Prompt),
    Tracked(u32),
}

#[derive(Default)]
struct Tracker {
    habits: Vec<Habit>,
    nags: HashMap<String, Nag>,
    last_prompt_at: u64,
}

impl Tracker {
    fn habit(&self, id: &str) -> Option<&Habit> {
        self.habits.iter().find(|habit| habit.id == id)
    }

    fn habit_mut(&mut self, id: &str) -> Result<&mut Habit, String> {
        self.habits
            .iter_mut()
            .find(|habit| habit.id == id)
            .ok_or_else(|| "Habit not found".to_string())
    }

    fn nagging(&self, id: &str, today: NaiveDate) -> bool {
        self.nags.get(id).is_some_and(|nag| nag.date == today)
    }

    /// Starts the day's reminders for a habit, or moves them on to the next one.
    fn fire(&mut self, id: &str, clock: Clock) -> Option<Prompt> {
        let today = clock.today();
        let habit = self.habit(id)?;
        if habit.check_ins.contains_key(&today) {
            return None;
        }
        let delay = habit.follow_up_minutes as u64 * 60_000;
        let count = self
            .nags
            .get(id)
            .filter(|nag| nag.date == today)
            .map_or(1, |nag| nag.count + 1);
        self.nags.insert(
            id.to_string(),
            Nag {
                date: today,
                count,
                next_at: clock.millis + delay,
            },
        );
        self.last_prompt_at = clock.millis;
        Some(Prompt {
            habit_id: id.to_string(),
            date: today,
            count,
            stage: if count == 1 {
                Stage::Remind
            } else {
                Stage::Chase
            },
        })
    }

    /// The next habit that needs the pet's attention, if any.
    fn due(&mut self, clock: Clock) -> Option<Prompt> {
        let today = clock.today();
        self.nags.retain(|_, nag| nag.date == today);
        if clock.millis < self.last_prompt_at + PROMPT_GAP_MILLIS {
            return None;
        }
        let id = self
            .habits
            .iter()
            .filter(|habit| !habit.check_ins.contains_key(&today))
            .find(|habit| match self.nags.get(&habit.id) {
                Some(nag) => nag.next_at <= clock.millis,
                None => {
                    habit.remind_enabled
                        && habit.quiet_on != Some(today)
                        && clock.time_passed(&habit.remind_at)
                }
            })?
            .id
            .clone();
        self.fire(&id, clock)
    }

    fn answer(&mut self, prompt: &Prompt, answer: Answer, clock: Clock) -> Result<Outcome, String> {
        let habit = self.habit_mut(&prompt.habit_id)?;
        if answer == Answer::Track {
            habit.check_ins.entry(prompt.date).or_insert(prompt.count);
            let count = habit.check_ins[&prompt.date];
            self.nags.remove(&prompt.habit_id);
            return Ok(Outcome::Tracked(count));
        }
        if prompt.date != clock.today() || habit.check_ins.contains_key(&prompt.date) {
            return Ok(Outcome::Nothing);
        }
        let next_at = clock.millis + habit.follow_up_minutes as u64 * 60_000;
        self.nags.insert(
            prompt.habit_id.clone(),
            Nag {
                date: prompt.date,
                count: prompt.count,
                next_at,
            },
        );
        if answer == Answer::Close && prompt.stage == Stage::Remind {
            self.last_prompt_at = clock.millis;
            return Ok(Outcome::FollowUp(Prompt {
                stage: Stage::FollowUp,
                ..prompt.clone()
            }));
        }
        Ok(Outcome::Nothing)
    }

    /// Sets a day by hand. Returns the reminder count when today becomes tracked.
    fn check(
        &mut self,
        id: &str,
        date: NaiveDate,
        done: bool,
        clock: Clock,
    ) -> Result<Option<u32>, String> {
        let today = clock.today();
        if date > today {
            return Err("You can't track a day that hasn't happened yet".to_string());
        }
        let count = self
            .nags
            .get(id)
            .filter(|nag| nag.date == date)
            .map_or(0, |nag| nag.count);
        let habit = self.habit_mut(id)?;
        if !done {
            habit.check_ins.remove(&date);
            // Undoing a check-in is usually a correction; don't start over at once.
            if date == today && clock.time_passed(&habit.remind_at) {
                habit.quiet_on = Some(today);
            }
            return Ok(None);
        }
        let count = *habit.check_ins.entry(date).or_insert(count);
        if date != today {
            return Ok(None);
        }
        self.nags.remove(id);
        Ok(Some(count))
    }
}

fn streak(check_ins: &BTreeMap<NaiveDate, u32>, today: NaiveDate) -> u32 {
    // Today still counts as open, so an untracked today doesn't end the streak.
    let mut day = if check_ins.contains_key(&today) {
        Some(today)
    } else {
        today.pred_opt()
    };
    let mut days = 0;
    while let Some(date) = day.filter(|date| check_ins.contains_key(date)) {
        days += 1;
        day = date.pred_opt();
    }
    days
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HabitDay {
    date: NaiveDate,
    done: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HabitView {
    id: String,
    name: String,
    remind_enabled: bool,
    remind_at: String,
    follow_up_minutes: u32,
    done_today: bool,
    /// How many reminders today has taken so far.
    reminders_today: u32,
    streak: u32,
    total_days: usize,
    /// The last seven days, ending today.
    week: Vec<HabitDay>,
}

fn view(tracker: &Tracker, habit: &Habit, today: NaiveDate) -> HabitView {
    HabitView {
        id: habit.id.clone(),
        name: habit.name.clone(),
        remind_enabled: habit.remind_enabled,
        remind_at: habit.remind_at.clone(),
        follow_up_minutes: habit.follow_up_minutes,
        done_today: habit.check_ins.contains_key(&today),
        reminders_today: habit.check_ins.get(&today).copied().unwrap_or_else(|| {
            tracker
                .nags
                .get(&habit.id)
                .filter(|nag| nag.date == today)
                .map_or(0, |nag| nag.count)
        }),
        streak: streak(&habit.check_ins, today),
        total_days: habit.check_ins.len(),
        week: (0..7)
            .rev()
            .filter_map(|back| today.checked_sub_days(Days::new(back)))
            .map(|date| HabitDay {
                date,
                done: habit.check_ins.contains_key(&date),
            })
            .collect(),
    }
}

pub struct Habits {
    tracker: Mutex<Tracker>,
    path: PathBuf,
}

fn load(path: &Path) -> Result<Vec<Habit>, String> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    match serde_json::from_str(&contents) {
        Ok(habits) => Ok(habits),
        Err(_) => {
            // Keep the unreadable history rather than saving over it.
            fs::rename(path, path.with_extension("unreadable.json"))
                .map_err(|error| error.to_string())?;
            Ok(Vec::new())
        }
    }
}

fn save(path: &Path, habits: &[Habit]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let json = serde_json::to_string_pretty(habits).map_err(|error| error.to_string())?;
    let partial = path.with_extension("json.tmp");
    fs::write(&partial, json).map_err(|error| error.to_string())?;
    fs::rename(&partial, path).map_err(|error| error.to_string())
}

pub fn create(app: &AppHandle) -> Result<Habits, String> {
    let path = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?
        .join("habits.json");
    Ok(Habits {
        tracker: Mutex::new(Tracker {
            habits: load(&path)?,
            ..Tracker::default()
        }),
        path,
    })
}

fn lock(habits: &Habits) -> Result<MutexGuard<'_, Tracker>, String> {
    habits.tracker.lock().map_err(|error| error.to_string())
}

/// Applies a change and saves it, undoing the change if it could not be saved.
fn change<T>(
    app: &AppHandle,
    apply: impl FnOnce(&mut Tracker, Clock) -> Result<T, String>,
) -> Result<T, String> {
    let habits = app.state::<Habits>();
    let result = {
        let mut tracker = lock(&habits)?;
        let previous = tracker.habits.clone();
        let result = apply(&mut tracker, Clock::now())?;
        if let Err(error) = save(&habits.path, &tracker.habits) {
            tracker.habits = previous;
            return Err(format!("Could not save your habits: {error}"));
        }
        result
    };
    let _ = app.emit("habits-changed", ());
    Ok(result)
}

fn view_of(app: &AppHandle, id: &str) -> Result<HabitView, String> {
    let habits = app.state::<Habits>();
    let tracker = lock(&habits)?;
    let habit = tracker
        .habit(id)
        .ok_or_else(|| "Habit not found".to_string())?;
    Ok(view(&tracker, habit, Clock::now().today()))
}

fn plural(count: u32, unit: &str) -> String {
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

fn thanks(count: u32) -> String {
    match count {
        0 => "Okay, thank you! I didn't even have to remind you.".to_string(),
        1 => "Okay, thank you! It only took you 1 reminder.".to_string(),
        _ => format!("Okay, thank you! It took you {count} reminders, come on now."),
    }
}

fn show(
    app: &AppHandle,
    title: String,
    message: String,
    visible_for_seconds: u32,
    prompt: Option<Prompt>,
) {
    let settings = super::current_pet_settings(app);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = super::show_pet(
            app,
            Some(title),
            message.clone(),
            0,
            visible_for_seconds,
            !message.is_empty(),
            settings.pet_size,
            settings.bubble_style,
            None,
            None,
            None,
            prompt,
        )
        .await;
    });
}

fn show_prompt(app: &AppHandle, prompt: Prompt) {
    let habits = app.state::<Habits>();
    let Some((name, minutes)) = lock(&habits).ok().and_then(|tracker| {
        let habit = tracker.habit(&prompt.habit_id)?;
        Some((habit.name.clone(), habit.follow_up_minutes))
    }) else {
        return;
    };
    let (title, message) = match prompt.stage {
        Stage::Remind => ("Habit reminder".to_string(), format!("Time for: {name}")),
        Stage::FollowUp => (
            name,
            format!(
                "Nice! Track your habit, or I'll remind you again in {}.",
                plural(minutes, "minute")
            ),
        ),
        Stage::Chase => (
            format!("Reminder {}", prompt.count),
            format!("\"{name}\" still isn't tracked. Did you do it?"),
        ),
    };
    show(app, title, message, 0, Some(prompt));
}

/// Stops a pet that is asking about a habit that no longer needs an answer.
fn calm_pet(app: &AppHandle) {
    if super::is_pet_visible(app.clone()).unwrap_or(false) {
        show(app, String::new(), String::new(), 2, None);
    }
}

fn say_thanks(app: &AppHandle, count: u32) {
    show(
        app,
        "Habit tracked".to_string(),
        thanks(count),
        THANKS_SECONDS,
        None,
    );
}

/// Called every second by the reminder scheduler.
pub fn tick(app: &AppHandle) {
    let habits = app.state::<Habits>();
    let prompt = lock(&habits)
        .ok()
        .and_then(|mut tracker| tracker.due(Clock::now()));
    if let Some(prompt) = prompt {
        let _ = app.emit("habits-changed", ());
        show_prompt(app, prompt);
    }
}

pub enum Linked {
    /// Show the reminder's own bubble, which then follows up on the habit.
    Show(Option<Prompt>),
    /// The habit is tracked, or the pet is already asking about it.
    Skip,
}

/// Decides what a reminder linked to a habit does when its time comes.
pub fn linked_reminder(app: &AppHandle, habit_id: &str) -> Linked {
    let habits = app.state::<Habits>();
    let Ok(mut tracker) = lock(&habits) else {
        return Linked::Show(None);
    };
    let clock = Clock::now();
    let Some(habit) = tracker.habit(habit_id) else {
        return Linked::Show(None);
    };
    if habit.check_ins.contains_key(&clock.today()) || tracker.nagging(habit_id, clock.today()) {
        return Linked::Skip;
    }
    Linked::Show(tracker.fire(habit_id, clock))
}

pub fn exists(app: &AppHandle, id: &str) -> bool {
    let habits = app.state::<Habits>();
    let found = lock(&habits).is_ok_and(|tracker| tracker.habit(id).is_some());
    found
}

/// Never waits on the main thread, so the native pet can call it from there.
pub fn answer(app: &AppHandle, prompt: Prompt, answer: Answer) -> Result<(), String> {
    match change(app, |tracker, clock| tracker.answer(&prompt, answer, clock))? {
        Outcome::Nothing => {}
        Outcome::FollowUp(prompt) => show_prompt(app, prompt),
        Outcome::Tracked(count) => say_thanks(app, count),
    }
    Ok(())
}

fn clean_fields(
    name: &str,
    remind_at: &str,
    follow_up_minutes: u32,
) -> Result<(String, String), String> {
    let name: String = name.trim().chars().take(MAX_NAME_CHARS).collect();
    if name.is_empty() {
        return Err("Habit name is required".to_string());
    }
    let time = NaiveTime::parse_from_str(remind_at, "%H:%M")
        .map_err(|_| "Choose a time for the reminder".to_string())?;
    if !(1..=240).contains(&follow_up_minutes) {
        return Err("The follow-up must be between 1 and 240 minutes".to_string());
    }
    Ok((name, time.format("%H:%M").to_string()))
}

#[tauri::command]
pub fn list_habits(app: AppHandle) -> Result<Vec<HabitView>, String> {
    let habits = app.state::<Habits>();
    let tracker = lock(&habits)?;
    let today = Clock::now().today();
    Ok(tracker
        .habits
        .iter()
        .map(|habit| view(&tracker, habit, today))
        .collect())
}

#[tauri::command]
pub fn create_habit(
    app: AppHandle,
    name: String,
    remind_enabled: bool,
    remind_at: String,
    follow_up_minutes: u32,
) -> Result<HabitView, String> {
    let (name, remind_at) = clean_fields(&name, &remind_at, follow_up_minutes)?;
    let id = change(&app, |tracker, clock| {
        let id = format!("habit-{}", clock.millis);
        if tracker.habit(&id).is_some() {
            return Err("Please try adding the habit again".to_string());
        }
        tracker.habits.push(Habit {
            id: id.clone(),
            name,
            remind_enabled,
            quiet_on: clock.time_passed(&remind_at).then(|| clock.today()),
            remind_at,
            follow_up_minutes,
            check_ins: BTreeMap::new(),
        });
        Ok(id)
    })?;
    view_of(&app, &id)
}

#[tauri::command]
pub fn update_habit(
    app: AppHandle,
    id: String,
    name: String,
    remind_enabled: bool,
    remind_at: String,
    follow_up_minutes: u32,
) -> Result<HabitView, String> {
    let (name, remind_at) = clean_fields(&name, &remind_at, follow_up_minutes)?;
    let stopped = change(&app, |tracker, clock| {
        let habit = tracker.habit_mut(&id)?;
        let rescheduled = habit.remind_enabled != remind_enabled || habit.remind_at != remind_at;
        habit.name = name;
        habit.follow_up_minutes = follow_up_minutes;
        if rescheduled {
            habit.quiet_on = clock.time_passed(&remind_at).then(|| clock.today());
            habit.remind_enabled = remind_enabled;
            habit.remind_at = remind_at;
        }
        Ok(rescheduled && tracker.nags.remove(&id).is_some())
    })?;
    if stopped {
        calm_pet(&app);
    }
    view_of(&app, &id)
}

#[tauri::command]
pub fn delete_habit(app: AppHandle, id: String) -> Result<(), String> {
    let stopped = change(&app, |tracker, _| {
        tracker.habit_mut(&id)?;
        tracker.habits.retain(|habit| habit.id != id);
        Ok(tracker.nags.remove(&id).is_some())
    })?;
    if stopped {
        calm_pet(&app);
    }
    super::unlink_habit(&app, &id)
}

#[tauri::command]
pub fn set_habit_check(
    app: AppHandle,
    id: String,
    date: NaiveDate,
    done: bool,
) -> Result<HabitView, String> {
    let tracked = change(&app, |tracker, clock| tracker.check(&id, date, done, clock))?;
    if let Some(count) = tracked {
        if count > 0 || super::is_pet_visible(app.clone()).unwrap_or(false) {
            say_thanks(&app, count);
        }
    }
    view_of(&app, &id)
}

/// Shows the next reminder right away.
#[tauri::command]
pub fn remind_habit_now(app: AppHandle, id: String) -> Result<HabitView, String> {
    let prompt = {
        let habits = app.state::<Habits>();
        let prompt = lock(&habits)?.fire(&id, Clock::now());
        prompt.ok_or("This habit is already tracked today")?
    };
    show_prompt(&app, prompt);
    view_of(&app, &id)
}

#[tauri::command]
pub fn answer_habit(app: AppHandle, prompt: Prompt, answer: Answer) -> Result<(), String> {
    self::answer(&app, prompt, answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: u32, time: &str) -> Clock {
        let local = NaiveDate::from_ymd_opt(2027, 1, day)
            .unwrap()
            .and_time(NaiveTime::parse_from_str(time, "%H:%M").unwrap());
        Clock {
            millis: local.and_utc().timestamp_millis() as u64,
            local,
        }
    }

    fn tracker(times: &[&str]) -> Tracker {
        Tracker {
            habits: times
                .iter()
                .enumerate()
                .map(|(index, time)| Habit {
                    id: format!("h{index}"),
                    name: "Read".into(),
                    remind_enabled: true,
                    remind_at: time.to_string(),
                    follow_up_minutes: 10,
                    quiet_on: None,
                    check_ins: BTreeMap::new(),
                })
                .collect(),
            ..Tracker::default()
        }
    }

    #[test]
    fn follows_up_then_chases_until_tracked() {
        let mut tracker = tracker(&["18:00"]);
        assert!(tracker.due(at(1, "17:59")).is_none());
        let first = tracker.due(at(1, "18:00")).unwrap();
        assert_eq!((first.count, first.stage), (1, Stage::Remind));
        assert!(!first.asks());

        let Outcome::FollowUp(follow_up) = tracker
            .answer(&first, Answer::Close, at(1, "18:02"))
            .unwrap()
        else {
            panic!("closing the first reminder should follow up");
        };
        assert_eq!((follow_up.count, follow_up.stage), (1, Stage::FollowUp));
        assert_eq!(
            tracker
                .answer(&follow_up, Answer::Later, at(1, "18:03"))
                .unwrap(),
            Outcome::Nothing
        );

        assert!(tracker.due(at(1, "18:12")).is_none());
        let second = tracker.due(at(1, "18:13")).unwrap();
        assert_eq!((second.count, second.stage), (2, Stage::Chase));
        assert_eq!(
            tracker
                .answer(&second, Answer::Track, at(1, "18:14"))
                .unwrap(),
            Outcome::Tracked(2)
        );
        assert!(tracker.due(at(1, "23:59")).is_none());
        assert_eq!(tracker.due(at(2, "18:00")).unwrap().count, 1);
    }

    #[test]
    fn closing_a_chase_waits_without_another_follow_up() {
        let mut tracker = tracker(&["18:00"]);
        tracker.fire("h0", at(1, "18:00"));
        let chase = tracker.fire("h0", at(1, "18:10")).unwrap();
        assert_eq!(
            tracker
                .answer(&chase, Answer::Close, at(1, "18:11"))
                .unwrap(),
            Outcome::Nothing
        );
        assert_eq!(tracker.due(at(1, "18:21")).unwrap().count, 3);
    }

    #[test]
    fn ignored_reminders_still_come_back() {
        let mut tracker = tracker(&["18:00"]);
        tracker.due(at(1, "18:00")).unwrap();
        assert_eq!(tracker.due(at(1, "18:10")).unwrap().stage, Stage::Chase);
    }

    #[test]
    fn an_answer_after_midnight_counts_for_the_day_asked() {
        let mut tracker = tracker(&["23:50"]);
        let prompt = tracker.due(at(1, "23:50")).unwrap();
        assert!(tracker.due(at(2, "00:05")).is_none());
        tracker
            .answer(&prompt, Answer::Track, at(2, "00:05"))
            .unwrap();
        let days: Vec<_> = tracker.habits[0].check_ins.keys().copied().collect();
        assert_eq!(days, [at(1, "00:00").today()]);
        assert_eq!(
            tracker
                .answer(&prompt, Answer::Later, at(2, "00:06"))
                .unwrap(),
            Outcome::Nothing
        );
        assert!(tracker.nags.is_empty());
    }

    #[test]
    fn habits_at_the_same_time_take_turns() {
        let mut tracker = tracker(&["18:00", "18:00"]);
        assert_eq!(tracker.due(at(1, "18:00")).unwrap().habit_id, "h0");
        assert!(tracker.due(at(1, "18:00")).is_none());
        assert_eq!(tracker.due(at(1, "18:01")).unwrap().habit_id, "h1");
    }

    #[test]
    fn respects_quiet_days_and_disabled_reminders() {
        let mut tracker = tracker(&["08:00", "08:00"]);
        tracker.habits[0].quiet_on = Some(at(1, "00:00").today());
        tracker.habits[1].remind_enabled = false;
        assert!(tracker.due(at(1, "09:00")).is_none());
        assert_eq!(tracker.due(at(2, "09:00")).unwrap().habit_id, "h0");
    }

    #[test]
    fn checking_by_hand_ends_reminders_and_can_be_undone() {
        let mut tracker = tracker(&["18:00"]);
        let now = at(1, "18:05");
        tracker.due(at(1, "18:00")).unwrap();
        assert_eq!(
            tracker.check("h0", now.today(), true, now).unwrap(),
            Some(1)
        );
        assert!(tracker.nags.is_empty());
        assert_eq!(tracker.check("h0", now.today(), false, now).unwrap(), None);
        assert!(tracker.due(at(1, "19:00")).is_none());
        assert!(tracker
            .check("h0", at(2, "00:00").today(), true, now)
            .is_err());
        assert!(tracker.check("missing", now.today(), true, now).is_err());
    }

    #[test]
    fn counts_streaks_through_an_open_today() {
        let day = |day| at(day, "00:00").today();
        let days = |list: &[u32]| {
            list.iter()
                .map(|d| (day(*d), 1))
                .collect::<BTreeMap<_, _>>()
        };
        assert_eq!(streak(&days(&[3, 4, 5]), day(5)), 3);
        assert_eq!(streak(&days(&[3, 4]), day(5)), 2);
        assert_eq!(streak(&days(&[3, 5]), day(5)), 1);
        assert_eq!(streak(&days(&[3]), day(5)), 0);
        assert_eq!(streak(&days(&[]), day(5)), 0);
    }

    #[test]
    fn saves_history_and_keeps_unreadable_files() {
        let directory =
            std::env::temp_dir().join(format!("baalert-habits-test-{}", std::process::id()));
        let path = directory.join("habits.json");
        let mut tracker = tracker(&["18:00"]);
        let now = at(1, "18:05");
        tracker.check("h0", now.today(), true, now).unwrap();
        save(&path, &tracker.habits).unwrap();
        assert_eq!(load(&path).unwrap()[0].check_ins[&now.today()], 0);

        fs::write(&path, "{ not json").unwrap();
        assert!(load(&path).unwrap().is_empty());
        assert!(!path.exists());
        assert!(directory.join("habits.unreadable.json").exists());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn words_the_thank_you_by_reminder_count() {
        assert!(thanks(1).ends_with("1 reminder."));
        assert!(thanks(2).contains("2 reminders, come on now"));
        assert_eq!(
            clean_fields(" Read ", "07:05", 10).unwrap(),
            ("Read".into(), "07:05".into())
        );
        assert!(clean_fields("  ", "07:05", 10).is_err());
        assert!(clean_fields("Read", "", 10).is_err());
        assert!(clean_fields("Read", "07:05", 0).is_err());
    }
}
