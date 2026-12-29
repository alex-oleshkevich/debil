//! What a person and an agent use beside the conversation, where the folder is.

use super::*;

/// So often a window hears of what runs at most.
const PACE: Duration = Duration::from_millis(100);

impl Server {
    /// Tells the windows what is new as long as there is a server.
    pub(super) fn follow_tools(&self) {
        let (me, mut changes) = (self.me.clone(), self.tests.watch());
        spawn_local(async move {
            while changes.changed().await.is_ok() {
                let Some(server) = me.upgrade() else { return };
                {
                    let mut server = server.borrow_mut();
                    server.tell_tests();
                    server.tell();
                }
                drop(server);
                tokio::time::sleep(PACE).await;
            }
        });
    }

    fn tell_tests(&mut self) {
        // Whoever comes gets everything.
        if self.windows.is_empty() {
            return;
        }
        for folder in self.tests.folders() {
            if let Some((piece, known)) = self.tests.piece(&folder, self.tested.get(&folder)) {
                self.tested.insert(folder, known);
                self.news.push((None, Told::Tests(piece)));
            }
        }
    }

    pub(super) fn all_tests(&self) -> Vec<testing::Piece> {
        let folders = self.tests.folders();
        let pieces = folders.iter().filter_map(|folder| self.tests.piece(folder, None));
        pieces.map(|(piece, _)| piece).collect()
    }

    pub(super) fn test(&mut self, folder: &Path, command: &str, reply: Reply) {
        let begun = self.tests.begin(folder, command).map(|ready| {
            let tests = self.tests.clone();
            // Not one of the threads that the end of the server waits for.
            std::thread::spawn(move || tests.finish(ready));
            String::new()
        });
        // Whoever hears that they run sees it too.
        self.tell_tests();
        reply.give(self, begun.map_err(|error| format!("{error:#}")));
    }
}
