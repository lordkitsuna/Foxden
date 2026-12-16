//! `UserAccessRow`: a row of the `user_access` view, mapped to
//! `foxden_core::UserAccess`.

use foxden_core::AccessSchedule;
use foxden_core::PermissionKind;
use foxden_core::UserAccess;
use uuid::Uuid;

use crate::Error;

pub struct UserAccessRow {
    pub id: Uuid,
    pub username: String,
    pub permissions: Vec<String>,
    pub schedule_days: Vec<String>,
    pub schedule_starts: Vec<f64>,
    pub schedule_ends: Vec<f64>,
}

impl TryFrom<UserAccessRow> for UserAccess {
    type Error = Error;

    fn try_from(row: UserAccessRow) -> Result<Self, Error> {
        let permissions = row
            .permissions
            .iter()
            .map(|name| name.parse::<PermissionKind>())
            .collect::<Result<_, _>>()?;
        let mut access_schedules = Vec::with_capacity(row.schedule_days.len());
        for ((day, start_hour), end_hour) in row
            .schedule_days
            .iter()
            .zip(row.schedule_starts)
            .zip(row.schedule_ends)
        {
            access_schedules.push(AccessSchedule {
                day_of_week: day.parse()?,
                start_hour,
                end_hour,
            });
        }
        Ok(Self {
            id: row.id,
            username: row.username,
            permissions,
            access_schedules,
        })
    }
}
