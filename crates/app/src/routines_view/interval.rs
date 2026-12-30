use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Ends {
    Runs,
    Time,
}

#[derive(Clone, PartialEq)]
pub(super) struct IntervalDraft {
    hours: String,
    ends: Ends,
    runs: String,
    date: Date,
    time: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    Hours,
    First,
    Runs,
    Date,
    Time,
}

impl IntervalDraft {
    pub(super) fn from_schedule(schedule: Option<&Recurrence>) -> Self {
        let mut draft = Self {
            hours: "2".into(),
            runs: "10".into(),
            ends: Ends::Runs,
            date: Date::Single(None),
            time: String::new(),
        };
        if let Some(Recurrence::Interval { hours, limit, .. }) = schedule {
            draft.hours = hours.to_string();
            match limit {
                IntervalLimit::Runs(n) => draft.runs = n.to_string(),
                IntervalLimit::Until(end) => {
                    draft.ends = Ends::Time;
                    draft.date = local_date(*end);
                    draft.time = end
                        .as_utc()
                        .to_zoned_datetime(jiff::tz::TimeZone::system())
                        .strftime("%H:%M")
                        .to_string();
                }
            }
        }
        draft
    }

    pub(super) fn schedule(
        &self,
        editing: Option<&RoutineDefinition>,
        date: Date,
        time: jiff::civil::Time,
    ) -> Result<Recurrence, (Field, &'static str)> {
        let (previous, until) = match editing.map(|r| &r.recurrence) {
            Some(Recurrence::Interval { first, limit, .. }) => (
                Some(*first),
                match limit {
                    IntervalLimit::Until(t) => Some(*t),
                    IntervalLimit::Runs(_) => None,
                },
            ),
            _ => (None, None),
        };
        let positive = |s: &str| s.trim().parse::<u32>().ok().filter(|n| *n > 0);
        let hours =
            positive(&self.hours).ok_or((Field::Hours, "Enter a whole number of hours."))?;
        let zone = jiff::tz::TimeZone::system();
        let civil = |date: Date| date.start().and_then(|d| d.to_string().parse().ok());
        let start = civil(date).ok_or((Field::First, "Choose a first run date."))?;
        let first = presentation::local_instant(previous, start, time, &zone)
            .map_err(|e| (Field::First, e))?;
        let limit = match self.ends {
            Ends::Runs => {
                let runs = positive(&self.runs).ok_or((Field::Runs, "Enter at least 1 run."))?;
                if editing.is_some_and(|r| r.runs_started > runs) {
                    return Err((Field::Runs, "Include the runs already started."));
                }
                IntervalLimit::Runs(runs)
            }
            Ends::Time => {
                let end_date = civil(self.date).ok_or((Field::Date, "Choose an end date."))?;
                let (h, m) = parse_clock(&self.time).ok_or((Field::Time, INVALID_TIME_MESSAGE))?;
                let end = presentation::local_instant(
                    until,
                    end_date,
                    jiff::civil::time(h, m, 0, 0),
                    &zone,
                )
                .map_err(|e| (Field::Time, e))?;
                if end < first {
                    return Err((Field::Date, "Choose an end after the first run."));
                }
                IntervalLimit::Until(end)
            }
        };
        Ok(Recurrence::Interval {
            first,
            hours,
            limit,
        })
    }
}

pub(super) struct IntervalFields {
    pub(super) hours: Entity<InputState>,
    pub(super) runs: Entity<InputState>,
    pub(super) ends: Ends,
    pub(super) date: Entity<DatePickerState>,
    pub(super) time: Entity<InputState>,
    pub(super) show_errors: bool,
    _subscriptions: Vec<Subscription>,
}

impl IntervalFields {
    pub(super) fn new(window: &mut Window, cx: &mut Context<RoutinesView>) -> Self {
        let hours = cx.new(|cx| InputState::new(window, cx));
        let runs = cx.new(|cx| InputState::new(window, cx));
        let date = cx.new(|cx| DatePickerState::new(window, cx));
        let time = cx.new(|cx| InputState::new(window, cx).placeholder("20:45"));
        let mut subscriptions = vec![cx.subscribe_in(&date, window, |view, _, _, window, cx| {
            view.discard_failed_save(window, cx);
            cx.notify();
        })];
        for field in [&hours, &runs, &time] {
            subscriptions.push(
                cx.subscribe_in(field, window, |view, _, event, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        view.discard_failed_save(window, cx);
                        cx.notify();
                    }
                }),
            );
        }
        Self {
            hours,
            runs,
            date,
            time,
            ends: Ends::Runs,
            show_errors: false,
            _subscriptions: subscriptions,
        }
    }
    pub(super) fn snapshot(&self, cx: &gpui::App) -> IntervalDraft {
        IntervalDraft {
            hours: self.hours.read(cx).value().to_string(),
            runs: self.runs.read(cx).value().to_string(),
            date: self.date.read(cx).date(),
            time: self.time.read(cx).value().to_string(),
            ends: self.ends,
        }
    }
    pub(super) fn restore(
        &mut self,
        draft: IntervalDraft,
        window: &mut Window,
        cx: &mut Context<RoutinesView>,
    ) {
        self.ends = draft.ends;
        self.show_errors = false;
        self.date
            .update(cx, |picker, cx| picker.set_date(draft.date, window, cx));
        for (field, value) in [
            (&self.hours, draft.hours),
            (&self.runs, draft.runs),
            (&self.time, draft.time),
        ] {
            field.update(cx, |input, cx| input.set_value(value, window, cx));
        }
    }
}
