//! `UserItemData`: one user's play state, favourite and rating for the
//! items sharing a user data key (Jellyfin `UserItemData`).

use chrono::DateTime;
use chrono::Utc;
use thiserror::Error;

/// A rating of at least this likes the item (`UserItemData.MinLikeValue`).
pub const MIN_LIKE_VALUE: f64 = 6.5;

/// A user's rating of an item, 0 to 10.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct UserRating(f64);

/// A rating outside 0 to 10 (Jellyfin's `ArgumentOutOfRangeException`).
#[derive(Debug, Clone, Copy, PartialEq, Error)]
#[error("A 0 to 10 rating is required for UserItemData.")]
pub struct RatingOutOfRange;

impl UserRating {
    /// The rating `like` stands for: 10 for liked, 1 for disliked.
    #[must_use]
    pub const fn from_likes(like: bool) -> Self {
        Self(if like { 10.0 } else { 1.0 })
    }

    /// `value` as a rating.
    ///
    /// # Errors
    /// `value` is below 0, above 10 or not a number.
    pub fn try_new(value: f64) -> Result<Self, RatingOutOfRange> {
        if (0.0..=10.0).contains(&value) {
            Ok(Self(value))
        } else {
            Err(RatingOutOfRange)
        }
    }

    /// The number.
    #[must_use]
    pub const fn value(self) -> f64 {
        self.0
    }

    /// Whether the rating means the user likes the item.
    #[must_use]
    pub fn is_liked(self) -> bool {
        self.0 >= MIN_LIKE_VALUE
    }
}

/// A user's data for one user data key.
#[derive(Debug, Clone, PartialEq)]
pub struct UserItemData {
    /// The user data key it is stored under (`Key`).
    pub key: String,
    pub rating: Option<UserRating>,
    pub playback_position_ticks: i64,
    pub play_count: i32,
    pub is_favorite: bool,
    pub last_played_date: Option<DateTime<Utc>>,
    pub played: bool,
    pub audio_stream_index: Option<i32>,
    pub subtitle_stream_index: Option<i32>,
}

impl UserItemData {
    /// Nothing recorded yet under `key`.
    #[must_use]
    pub const fn new(key: String) -> Self {
        Self {
            key,
            rating: None,
            playback_position_ticks: 0,
            play_count: 0,
            is_favorite: false,
            last_played_date: None,
            played: false,
            audio_stream_index: None,
            subtitle_stream_index: None,
        }
    }

    /// Liked, disliked, or not rated (`Likes`, derived from the rating).
    #[must_use]
    pub fn likes(&self) -> Option<bool> {
        self.rating.map(UserRating::is_liked)
    }

    /// Sets the rating for a like (10), a dislike (1) or neither (`None`).
    pub const fn set_likes(&mut self, likes: Option<bool>) {
        self.rating = match likes {
            Some(like) => Some(UserRating::from_likes(like)),
            None => None,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratings_are_zero_to_ten() {
        assert!(UserRating::try_new(0.0).is_ok(), "0 is valid");
        assert!(UserRating::try_new(10.0).is_ok(), "10 is valid");
        assert_eq!(UserRating::try_new(10.5), Err(RatingOutOfRange));
        assert_eq!(UserRating::try_new(-0.1), Err(RatingOutOfRange));
        assert_eq!(UserRating::try_new(f64::NAN), Err(RatingOutOfRange));
    }

    #[test]
    fn likes_follow_the_rating() {
        let mut data = UserItemData::new("key".to_owned());
        assert_eq!(data.likes(), None);
        data.rating = Some(UserRating::try_new(6.5).expect("valid"));
        assert_eq!(data.likes(), Some(true));
        data.rating = Some(UserRating::try_new(6.4).expect("valid"));
        assert_eq!(data.likes(), Some(false));
        data.set_likes(Some(true));
        assert_eq!(data.rating.map(UserRating::value), Some(10.0));
        data.set_likes(Some(false));
        assert_eq!(data.rating.map(UserRating::value), Some(1.0));
        data.set_likes(None);
        assert_eq!(data.rating, None);
    }
}
