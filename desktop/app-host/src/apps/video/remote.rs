//! The shell's media controls (MPRIS).

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::glib;
use mpris_server::{Metadata, PlaybackStatus, Player, Time, TrackId, zbus};
use pikko_app_bridge::{MAX_VIDEO_SPEED, MIN_VIDEO_SPEED, VideoStatus, VideoView};

/// What someone asks for from outside the window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ask {
    Play(bool),
    PlayOrPause,
    /// That many milliseconds on, or back.
    Skip(i64),
    To(u64),
    Volume(u8),
    Speed(u16),
    FullScreen(bool),
    Show,
}

struct Told {
    view: VideoView,
    jumped: bool,
}

/// Claims its name on the bus with the first film.
#[derive(Default)]
pub struct Remote {
    tell: RefCell<Option<async_channel::Sender<Told>>>,
}

fn percent(part: f64) -> f64 {
    (part * 100.0).round()
}

fn ms(t: Time) -> i64 {
    t.as_micros() / 1000
}

fn status_of(view: &VideoView) -> PlaybackStatus {
    match view.status {
        VideoStatus::Playing => PlaybackStatus::Playing,
        VideoStatus::Paused | VideoStatus::Opening => PlaybackStatus::Paused,
        VideoStatus::Empty | VideoStatus::Ended | VideoStatus::Failed => PlaybackStatus::Stopped,
    }
}

async fn serve(ask: Rc<dyn Fn(Ask)>) -> zbus::Result<Player> {
    let player = Player::builder("pikko-video")
        .identity("Video player")
        .desktop_entry("org.pikkoos.Video")
        .can_raise(true)
        .can_set_fullscreen(true)
        .can_play(true)
        .can_pause(true)
        .minimum_rate(f64::from(MIN_VIDEO_SPEED) / 100.0)
        .maximum_rate(f64::from(MAX_VIDEO_SPEED) / 100.0)
        .build()
        .await?;
    let on = |what: Ask| {
        let ask = ask.clone();
        move |_: &Player| ask(what)
    };
    player.connect_play(on(Ask::Play(true)));
    player.connect_pause(on(Ask::Play(false)));
    player.connect_stop(on(Ask::Play(false)));
    player.connect_play_pause(on(Ask::PlayOrPause));
    player.connect_raise(on(Ask::Show));
    let a = ask.clone();
    player.connect_seek(move |_, by| a(Ask::Skip(ms(by))));
    let a = ask.clone();
    player.connect_set_position(move |p, film, at| {
        // The specification: ignored for a film that isn't on any more, or a place it hasn't got.
        if p.metadata().trackid().as_ref() == Some(film)
            && let Ok(at) = u64::try_from(ms(at))
        {
            a(Ask::To(at));
        }
    });
    let a = ask.clone();
    player.connect_set_volume(move |_, v| a(Ask::Volume(percent(v).clamp(0.0, 100.0) as u8)));
    let a = ask.clone();
    player.connect_set_rate(move |_, r| {
        let (least, most) = (f64::from(MIN_VIDEO_SPEED), f64::from(MAX_VIDEO_SPEED));
        a(Ask::Speed(percent(r).clamp(least, most) as u16));
    });
    player.connect_set_fullscreen(move |_, on| ask(Ask::FullScreen(on)));
    Ok(player)
}

async fn say(player: &Player, film: u32, told: &Told) -> zbus::Result<()> {
    let v = &told.view;
    let time = |t: u64| Time::from_millis(i64::try_from(t).unwrap_or(0));
    let mut about = Metadata::new();
    if !v.name.is_empty() {
        about.set_trackid(TrackId::try_from(format!("/org/pikkoos/Video/film/{film}")).ok());
        about.set_title(Some(v.name.clone()));
        about.set_length(v.length.map(time));
    }
    player.set_position(time(v.at));
    player.set_metadata(about).await?;
    player.set_can_seek(v.can_seek).await?;
    player.set_playback_status(status_of(v)).await?;
    player.set_rate(f64::from(v.speed) / 100.0).await?;
    let volume = if v.muted { 0 } else { v.volume };
    player.set_volume(f64::from(volume) / 100.0).await?;
    player.set_fullscreen(v.full_screen).await?;
    if told.jumped {
        player.seeked(time(v.at)).await?;
    }
    Ok(())
}

impl Remote {
    /// Tells the bus how the film stands; `jumped`: it was moved to another place.
    pub fn tell(&self, view: &VideoView, jumped: bool, ask: &Rc<dyn Fn(Ask)>) {
        let mut tell = self.tell.borrow_mut();
        let tx = tell.get_or_insert_with(|| {
            let (tx, rx) = async_channel::unbounded();
            glib::spawn_future_local(run(rx, ask.clone()));
            tx
        });
        let _ = tx.try_send(Told {
            view: view.clone(),
            jumped,
        });
    }
}

async fn run(rx: async_channel::Receiver<Told>, ask: Rc<dyn Fn(Ask)>) {
    let player = match serve(ask).await {
        Ok(player) => player,
        Err(e) => return eprintln!("pikko-app: video: no media controls: {e}"),
    };
    glib::spawn_future_local(player.run());
    let (mut film, mut name) = (0, None);
    while let Ok(mut told) = rx.recv().await {
        // Only the newest counts.
        while let Ok(newer) = rx.try_recv() {
            told = Told {
                jumped: told.jumped || newer.jumped,
                ..newer
            };
        }
        if told.view.status == VideoStatus::Opening || name.as_ref() != Some(&told.view.name) {
            film += 1;
            name = Some(told.view.name.clone());
        }
        if let Err(e) = say(&player, film, &told).await {
            eprintln!("pikko-app: video: media controls: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fraction_rounds_to_the_nearest_percent() {
        assert_eq!(percent(0.29), 29.0);
        assert_eq!(percent(1.25), 125.0);
        assert_eq!(ms(Time::from_micros(-10_000_000)), -10_000);
    }
}
