use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{gio, glib};

use super::core::{PodcastsCore, Rows};

const INTERRUPTED: &str = "Podcasts had to stop. Close it and open it again.";

type Opened = Result<PodcastsCore, String>;
/// What to do, and then what to answer.
type Job = Box<dyn FnOnce(&mut Opened) -> Box<dyn FnOnce()> + Send>;

/// The thread that reads and writes the shows, one thing after the other.
pub struct Shelf {
    jobs: Option<mpsc::Sender<Job>>,
    left: Arc<AtomicUsize>,
    thread: Option<thread::JoinHandle<()>>,
}

/// However the thread ends, nothing is waited for after it.
struct End(Arc<AtomicUsize>);

impl End {
    fn one(&self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Drop for End {
    fn drop(&mut self) {
        self.0.store(0, Ordering::SeqCst);
    }
}

impl Shelf {
    /// `told` hears the rows after each change, before the change is answered.
    pub fn start(
        open: impl FnOnce() -> Opened + Send + 'static,
        told: async_channel::Sender<Rows>,
    ) -> std::io::Result<Shelf> {
        let (jobs, queue) = mpsc::channel::<Job>();
        let left = Arc::new(AtomicUsize::new(0));
        let end = End(left.clone());
        let work = move || {
            let mut core = open();
            let mut last = core.as_ref().map(PodcastsCore::rows).unwrap_or_default();
            while let Ok(job) = queue.recv() {
                let answer = job(&mut core);
                if let Some(rows) = core.as_ref().ok().map(PodcastsCore::rows)
                    && rows != last
                {
                    last = rows.clone();
                    let _ = told.try_send(rows);
                }
                answer();
                end.one();
            }
        };
        let thread = thread::Builder::new()
            .name("podcasts-shelf".to_owned())
            .spawn(work)?;
        Ok(Shelf {
            jobs: Some(jobs),
            left,
            thread: Some(thread),
        })
    }

    /// Done in the order asked, also when nobody waits for the answer.
    pub fn ask<T, F>(&self, job: F) -> impl Future<Output = Result<T, String>> + use<T, F>
    where
        T: Send + 'static,
        F: FnOnce(&mut PodcastsCore) -> Result<T, String> + Send + 'static,
    {
        let (tx, rx) = async_channel::bounded(1);
        let job: Job = Box::new(move |core| {
            let done = match core {
                Ok(core) => job(core),
                Err(why) => Err(why.clone()),
            };
            Box::new(move || {
                let _ = tx.try_send(done);
            })
        });
        self.left.fetch_add(1, Ordering::SeqCst);
        if self
            .jobs
            .as_ref()
            .is_none_or(|jobs| jobs.send(job).is_err())
        {
            self.left.store(0, Ordering::SeqCst);
        }
        async move {
            let done = rx.recv().await;
            done.unwrap_or_else(|_| Err(INTERRUPTED.to_owned()))
        }
    }

    /// The program doesn't end before everything is written.
    pub fn hold_until_done(&self) {
        let left = self.left.clone();
        let done = move || left.load(Ordering::SeqCst) == 0;
        if done() {
            return;
        }
        let Some(app) = gio::Application::default() else {
            return;
        };
        let held = app.hold();
        glib::timeout_add_local(Duration::from_millis(20), move || {
            let _held = &held;
            if done() {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }
}

impl Drop for Shelf {
    /// Whatever is left is done first.
    fn drop(&mut self) {
        self.jobs = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
