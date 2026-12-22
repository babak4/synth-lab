//! The files the system asks the app to open: a double click or "Open With" in Finder, a drop on
//! the Dock icon, `open -a`. macOS sends them as an `aevt`/`odoc` Apple event, not as arguments.
//!
//! winit owns the application delegate, so rather than replacing it or adding to its class, this
//! takes the Apple event itself. `AppKit` installs a handler of its own for it while the app
//! finishes launching, then posts "will finish launching", and only then delivers the event the
//! app was launched with. A handler installed on that notification therefore gets that event and
//! every later one. The handler runs on the main thread.
// Objective-C is all this module does.
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};

use objc2::rc::Retained;
use objc2::runtime::NSObject;
use objc2::{AnyThread, DefinedClass, MainThreadMarker, define_class, msg_send, sel};
use objc2_app_kit::NSApplicationWillFinishLaunchingNotification;
use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager, NSNotification, NSNotificationCenter};

// The four-character codes of `AppleEvents.h`.
const CORE_EVENT_CLASS: u32 = u32::from_be_bytes(*b"aevt");
const OPEN_DOCUMENTS: u32 = u32::from_be_bytes(*b"odoc");
const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");

struct Ivars {
    paths: Sender<PathBuf>,
    wake: RefCell<Option<Box<dyn Fn()>>>,
    /// The handler is installed in the Apple event manager.
    installed: Cell<bool>,
}

define_class!(
    // SAFETY: `NSObject` has no requirements for subclasses, and `Handler` does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "SynthLabOpenDocumentsHandler"]
    #[ivars = Ivars]
    struct Handler;

    impl Handler {
        // SAFETY: a notification observer takes the notification and returns nothing.
        #[unsafe(method(applicationWillFinishLaunching:))]
        fn will_finish_launching(&self, _notification: &NSNotification) {
            // SAFETY: the handler has this selector with the two descriptors the manager passes,
            // and `OpenDocuments` removes it before the handler is released. The notification
            // comes on the main thread, so this and the events it brings stay on it.
            unsafe {
                NSAppleEventManager::sharedAppleEventManager()
                    .setEventHandler_andSelector_forEventClass_andEventID(
                        self,
                        sel!(handleOpenDocuments:withReplyEvent:),
                        CORE_EVENT_CLASS,
                        OPEN_DOCUMENTS,
                    );
            }
            self.ivars().installed.set(true);
        }

        // SAFETY: the signature of an Apple event handler: the event, the reply, no result.
        #[unsafe(method(handleOpenDocuments:withReplyEvent:))]
        fn handle_open_documents(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            let paths = paths_in(event);
            if paths.is_empty() {
                return;
            }
            for path in paths {
                // The receiver only goes when the handler is about to.
                let _ = self.ivars().paths.send(path);
            }
            if let Some(wake) = &*self.ivars().wake.borrow() {
                wake();
            }
        }
    }
);

impl Handler {
    fn new(paths: Sender<PathBuf>) -> Retained<Self> {
        let ivars = Ivars { paths, wake: RefCell::new(None), installed: Cell::new(false) };
        let this = Self::alloc().set_ivars(ivars);
        // SAFETY: `NSObject`'s `init` takes nothing and returns the initialised object.
        unsafe { msg_send![super(this), init] }
    }
}

/// The paths of the files an open-documents event names.
fn paths_in(event: &NSAppleEventDescriptor) -> Vec<PathBuf> {
    let Some(direct) = event.paramDescriptorForKeyword(DIRECT_OBJECT) else { return Vec::new() };
    // A list of files, or one on its own, which has no items. Items count from 1.
    let count = direct.numberOfItems();
    let files = if count > 0 {
        (1..=count).filter_map(|i| direct.descriptorAtIndex(i)).collect()
    } else {
        vec![direct]
    };
    files.iter().filter_map(|file| file.fileURLValue()?.to_file_path()).collect()
}

/// Collects the files the system asks to have opened.
pub struct OpenDocuments {
    handler: Retained<Handler>,
    paths: Receiver<PathBuf>,
}

impl std::fmt::Debug for OpenDocuments {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenDocuments").finish_non_exhaustive()
    }
}

impl OpenDocuments {
    /// Starts listening. Call it before the event loop runs, or the file the app was launched
    /// with is missed. The marker shows this is the main thread, where `AppKit` posts the
    /// notification and delivers the event. The value is neither `Send` nor `Sync`, so it, and
    /// the handler's state, stay on that thread.
    pub fn listen(_: MainThreadMarker) -> Self {
        let documents = Self::unobserved();
        // SAFETY: the observer has this selector, taking the notification, and `drop` removes the
        // observer before it is released. This is the main thread, the only one `AppKit` posts
        // the notification on, so nothing else reaches the handler's unsynchronised state.
        unsafe {
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                &documents.handler,
                sel!(applicationWillFinishLaunching:),
                Some(NSApplicationWillFinishLaunchingNotification),
                None,
            );
        }
        documents
    }

    /// The handler and its queue, hearing nothing until `listen` registers it. Tests use it as it
    /// is, on their own threads.
    fn unobserved() -> Self {
        let (send, paths) = channel();
        OpenDocuments { handler: Handler::new(send), paths }
    }

    /// Has `wake` called, on the main thread, when files arrive. Files that arrived before are
    /// kept for [`OpenDocuments::take`].
    pub fn wake_with(&self, wake: impl Fn() + 'static) {
        *self.handler.ivars().wake.borrow_mut() = Some(Box::new(wake));
    }

    /// The files asked for since the last call, oldest first.
    pub fn take(&self) -> Vec<PathBuf> {
        self.paths.try_iter().collect()
    }
}

impl Drop for OpenDocuments {
    fn drop(&mut self) {
        // SAFETY: removing an observer is allowed whether or not it was added. `OpenDocuments` is
        // not `Send`, so this is the thread that made it.
        unsafe { NSNotificationCenter::defaultCenter().removeObserver(&self.handler) };
        if self.handler.ivars().installed.get() {
            NSAppleEventManager::sharedAppleEventManager()
                .removeEventHandlerForEventClass_andEventID(CORE_EVENT_CLASS, OPEN_DOCUMENTS);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::path::Path;
    use std::rc::Rc;

    use objc2_foundation::NSURL;

    use super::*;

    /// An open-documents event carrying `direct`, as Finder sends it.
    fn event(direct: Option<&NSAppleEventDescriptor>) -> Retained<NSAppleEventDescriptor> {
        let event =
            NSAppleEventDescriptor::appleEventWithEventClass_eventID_targetDescriptor_returnID_transactionID(
                CORE_EVENT_CLASS,
                OPEN_DOCUMENTS,
                None,
                -1,
                0,
            );
        if let Some(direct) = direct {
            event.setParamDescriptor_forKeyword(direct, DIRECT_OBJECT);
        }
        event
    }

    fn file(path: &str) -> Retained<NSAppleEventDescriptor> {
        let url = NSURL::from_file_path(Path::new(path)).expect("an absolute path");
        NSAppleEventDescriptor::descriptorWithFileURL(&url)
    }

    /// Hands `event` to the handler through the selector `AppKit` would use.
    fn send(documents: &OpenDocuments, event: &NSAppleEventDescriptor) {
        let reply = NSAppleEventDescriptor::nullDescriptor();
        // SAFETY: the handler declares this selector with these two arguments and no result.
        unsafe {
            let () = msg_send![&documents.handler, handleOpenDocuments: event, withReplyEvent: &*reply];
        }
    }

    fn counting(documents: &OpenDocuments) -> Rc<Cell<u32>> {
        let wakes = Rc::new(Cell::new(0));
        let counter = Rc::clone(&wakes);
        documents.wake_with(move || counter.set(counter.get() + 1));
        wakes
    }

    #[test]
    fn a_list_of_files_gives_their_paths_in_order_and_wakes_once() {
        let documents = OpenDocuments::unobserved();
        let wakes = counting(&documents);
        let list = NSAppleEventDescriptor::listDescriptor();
        // Index 0 appends.
        list.insertDescriptor_atIndex(&file("/tmp/one.synthlab.json"), 0);
        list.insertDescriptor_atIndex(&file("/tmp/a song.synthlab.json"), 0);
        send(&documents, &event(Some(&list)));
        assert_eq!(
            documents.take(),
            [PathBuf::from("/tmp/one.synthlab.json"), PathBuf::from("/tmp/a song.synthlab.json")]
        );
        assert_eq!(wakes.get(), 1);
        assert_eq!(documents.take(), Vec::<PathBuf>::new());
    }

    #[test]
    fn a_single_file_outside_a_list_is_taken_too() {
        let documents = OpenDocuments::unobserved();
        send(&documents, &event(Some(&file("/tmp/one.synthlab.json"))));
        assert_eq!(documents.take(), [PathBuf::from("/tmp/one.synthlab.json")]);
    }

    #[test]
    fn an_event_without_files_gives_nothing_and_does_not_wake() {
        let documents = OpenDocuments::unobserved();
        let wakes = counting(&documents);
        send(&documents, &event(None));
        send(&documents, &event(Some(&NSAppleEventDescriptor::listDescriptor())));
        assert_eq!(documents.take(), Vec::<PathBuf>::new());
        assert_eq!(wakes.get(), 0);
    }
}
