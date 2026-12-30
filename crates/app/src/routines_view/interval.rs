use super::*;
use jiff::{civil::Weekday, tz::TimeZone};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Ends {
    Never,
    Runs,
    Time,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Unit {
    Minutes,
    Hours,
    Days,
    Weeks,
    Months,
}
impl Unit {
    pub(super) fn label(self, singular: bool) -> &'static str {
        let (one, many) = match self {
            Self::Minutes => ("minute", "minutes"),
            Self::Hours => ("hour", "hours"),
            Self::Days => ("day", "days"),
            Self::Weeks => ("week", "weeks"),
            Self::Months => ("month", "months"),
        };
        if singular { one } else { many }
    }
    pub(super) fn elapsed(minutes: u64) -> (Self, u64) {
        if minutes.is_multiple_of(60) {
            (Self::Hours, minutes / 60)
        } else {
            (Self::Minutes, minutes)
        }
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct IntervalDraft {
    every: String,
    unit: Unit,
    days: Vec<Weekday>,
    month_day: u8,
    ends: Ends,
    runs: String,
    date: Date,
    time: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    Every,
    Days,
    First,
    Runs,
    BelowStarted(u32),
    Date,
    Time,
}

pub(super) fn schedule_zone(schedule: Option<&Recurrence>) -> TimeZone {
    schedule
        .and_then(presentation::recurrence_zone_name)
        .and_then(|name| jiff::tz::TimeZoneDatabase::bundled().get(name).ok())
        .unwrap_or_else(TimeZone::system)
}
impl IntervalDraft {
    pub(super) fn from_schedule(schedule: Option<&Recurrence>) -> Self {
        let zone = schedule_zone(schedule);
        let anchor = schedule.and_then(Recurrence::calendar).map_or_else(
            || {
                jiff::Timestamp::now()
                    .to_zoned_datetime(zone.clone())
                    .date()
            },
            |r| r.anchor,
        );
        let (unit, every) = match schedule {
            Some(Recurrence::Interval { minutes, .. }) => Unit::elapsed(*minutes),
            Some(Recurrence::Weekly { repeat, .. }) => (Unit::Weeks, u64::from(repeat.every)),
            Some(Recurrence::Monthly { repeat, .. }) => (Unit::Months, u64::from(repeat.every)),
            Some(Recurrence::Daily { repeat, .. }) => (Unit::Days, u64::from(repeat.every)),
            _ => (Unit::Days, 1),
        };
        let days = match schedule {
            Some(Recurrence::Weekly { weekdays, .. }) => weekdays.clone(),
            _ => vec![anchor.weekday()],
        };
        let month_day = match schedule {
            Some(Recurrence::Monthly { day_of_month, .. }) => *day_of_month,
            _ => anchor.day().cast_unsigned(),
        };
        let mut draft = Self {
            every: every.to_string(),
            unit,
            days,
            month_day,
            ends: Ends::Never,
            runs: String::new(),
            date: Date::Single(None),
            time: String::new(),
        };
        match schedule.map(Recurrence::limit) {
            Some(IntervalLimit::Runs(n)) => {
                draft.ends = Ends::Runs;
                draft.runs = n.to_string();
            }
            Some(IntervalLimit::Until(at)) => {
                let end = at.as_utc().to_zoned_datetime(zone);
                draft.ends = Ends::Time;
                draft.date = picker_date(end.date());
                draft.time = end.strftime("%H:%M").to_string();
            }
            _ => {}
        }
        draft
    }
    pub(super) fn schedule(
        &self,
        editing: Option<&RoutineDefinition>,
        date: Date,
        time: jiff::civil::Time,
    ) -> Result<Recurrence, (Field, &'static str)> {
        let original = editing.map(|r| &r.recurrence);
        let civil = |date: Date| {
            date.start()
                .and_then(|d| d.to_string().parse::<jiff::civil::Date>().ok())
        };
        let invalid = (Field::Every, "Enter a whole number.");
        let every = self
            .every
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or(invalid)?;
        let anchor = civil(date).ok_or((Field::First, "Choose a start date."))?;
        let zone = schedule_zone(original);
        let mut schedule = match self.unit {
            Unit::Minutes | Unit::Hours => {
                let minutes = every
                    .checked_mul(if self.unit == Unit::Hours { 60 } else { 1 })
                    .filter(|n| *n <= u64::from(u32::MAX) * 60)
                    .ok_or(invalid)?;
                let previous = match original {
                    Some(Recurrence::Interval { first, .. }) => Some(*first),
                    _ => None,
                };
                let first = presentation::local_instant(previous, anchor, time, &zone)
                    .map_err(|e| (Field::First, e))?;
                Recurrence::Interval {
                    first,
                    minutes,
                    limit: IntervalLimit::Never,
                }
            }
            _ => {
                let repeat = hull_core::CalendarRepeat {
                    every: u32::try_from(every).map_err(|_| invalid)?,
                    anchor,
                    limit: IntervalLimit::Never,
                };
                let zone = zone
                    .iana_name()
                    .and_then(|name| ValidatedZone::parse(name).ok())
                    .ok_or((Field::First, "The schedule time zone is unavailable."))?;
                let at_local = match original {
                    Some(
                        Recurrence::Daily { at_local, .. }
                        | Recurrence::Weekly { at_local, .. }
                        | Recurrence::Monthly { at_local, .. },
                    ) if at_local.hour() == time.hour() && at_local.minute() == time.minute() => {
                        *at_local
                    }
                    _ => time,
                };
                match self.unit {
                    Unit::Weeks if self.days.is_empty() => {
                        return Err((Field::Days, "Choose at least one day."));
                    }
                    Unit::Weeks => Recurrence::Weekly {
                        weekdays: self.days.clone(),
                        repeat,
                        zone,
                        at_local,
                    },
                    Unit::Months => Recurrence::Monthly {
                        day_of_month: self.month_day,
                        repeat,
                        zone,
                        at_local,
                    },
                    _ => Recurrence::Daily {
                        repeat,
                        zone,
                        at_local,
                    },
                }
            }
        };
        if !schedule.has_matching_date() {
            return Err((Field::First, "Choose a start month with this day."));
        }
        let limit = match self.ends {
            Ends::Never => IntervalLimit::Never,
            Ends::Runs => {
                let n = self
                    .runs
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or((Field::Runs, "Enter at least 1 run."))?;
                if let Some(original) = editing.filter(|r| r.runs_started > n) {
                    return Err((
                        Field::BelowStarted(original.runs_started),
                        "Include the runs already started.",
                    ));
                }
                IntervalLimit::Runs(n)
            }
            Ends::Time => {
                let date = civil(self.date).ok_or((Field::Date, "Choose an end date."))?;
                let (h, m) = parse_clock(&self.time).ok_or((Field::Time, INVALID_TIME_MESSAGE))?;
                let previous = match original.map(Recurrence::limit) {
                    Some(IntervalLimit::Until(at)) => Some(at),
                    _ => None,
                };
                let end = presentation::local_instant(
                    previous,
                    date,
                    jiff::civil::time(h, m, 0, 0),
                    &zone,
                )
                .map_err(|e| (Field::Time, e))?;
                let first = match &schedule {
                    Recurrence::Interval { first, .. } => Some(*first),
                    _ => zone
                        .to_timestamp(anchor.at(0, 0, 0, 0))
                        .ok()
                        .and_then(Timestamp::from_utc)
                        .and_then(|start| hull_runtime::routine_preview(&schedule, 0, start, None)),
                };
                if first.is_none_or(|first| end < first) {
                    return Err((Field::Date, "Choose an end after the first run."));
                }
                IntervalLimit::Until(end)
            }
        };
        schedule.set_limit(limit);
        Ok(schedule)
    }
}

pub(super) struct IntervalFields {
    pub(super) every: Entity<InputState>,
    pub(super) runs: Entity<InputState>,
    pub(super) ends: Ends,
    pub(super) date: Entity<DatePickerState>,
    pub(super) time: Entity<InputState>,
    pub(super) unit: Unit,
    pub(super) days: Vec<Weekday>,
    pub(super) month_day: u8,
    _subscriptions: Vec<Subscription>,
}

impl IntervalFields {
    pub(super) fn new(window: &mut Window, cx: &mut Context<RoutinesView>) -> Self {
        let every = cx.new(|cx| InputState::new(window, cx));
        let runs = cx.new(|cx| InputState::new(window, cx));
        let date = cx.new(|cx| DatePickerState::new(window, cx));
        let time = cx.new(|cx| InputState::new(window, cx).placeholder("20:45"));
        let mut subscriptions = vec![cx.subscribe_in(&date, window, |view, _, _, window, cx| {
            view.discard_failed_save(window, cx);
            cx.notify();
        })];
        for field in [&every, &runs, &time] {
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
            every,
            runs,
            date,
            time,
            ends: Ends::Never,
            unit: Unit::Days,
            days: Vec::new(),
            month_day: 1,
            _subscriptions: subscriptions,
        }
    }
    pub(super) fn snapshot(&self, cx: &gpui::App) -> IntervalDraft {
        IntervalDraft {
            every: self.every.read(cx).value().to_string(),
            runs: self.runs.read(cx).value().to_string(),
            date: self.date.read(cx).date(),
            time: self.time.read(cx).value().to_string(),
            ends: self.ends,
            unit: self.unit,
            days: self.days.clone(),
            month_day: self.month_day,
        }
    }
    pub(super) fn restore(
        &mut self,
        draft: IntervalDraft,
        window: &mut Window,
        cx: &mut Context<RoutinesView>,
    ) {
        self.ends = draft.ends;
        self.unit = draft.unit;
        self.days = draft.days;
        self.month_day = draft.month_day;
        self.date
            .update(cx, |picker, cx| picker.set_date(draft.date, window, cx));
        for (field, value) in [
            (&self.every, draft.every),
            (&self.runs, draft.runs),
            (&self.time, draft.time),
        ] {
            field.update(cx, |input, cx| input.set_value(value, window, cx));
        }
    }
}
