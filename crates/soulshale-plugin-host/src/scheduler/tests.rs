use super::*;

extern "C" fn no_task(_: *mut std::ffi::c_void, _: abi::Ctx) -> Status {
    status::OK
}

fn spec(kind: u32, delay: u64, period: u64) -> abi::scheduler::TaskSpec {
    abi::scheduler::TaskSpec {
        size: abi::size_of::<abi::scheduler::TaskSpec>(),
        owner: abi::Owner {
            kind,
            world: abi::WorldHandle::NONE,
            pos: abi::BlockPos { x: 0, y: 0, z: 0 },
            entity: abi::Uuid::from_u128(0),
        },
        delay_ticks: delay,
        period_ticks: period,
        run: no_task,
        drop: None,
        user: std::ptr::null_mut(),
        retired: None,
        flags: abi::scheduler::task_flag::BETWEEN_TICKS,
    }
}

fn task(id: u64) -> Task {
    Task {
        id,
        plugin: u32::MAX,
        period: 0,
        entity: None,
        left: None,
        gone: false,
        background: false,
        unlocked: false,
        sandboxed: false,
        run: no_task,
        retired: None,
        drop: None,
        user: Shared(std::ptr::null_mut()),
    }
}

#[derive(Default)]
struct Lends(u32);

impl GlobalWorlds for Lends {
    fn lend(&mut self) {
        self.0 += 1;
    }

    fn with_world(
        &mut self,
        _world: u32,
        _f: &mut dyn FnMut(&mut dyn crate::api::World) -> Status,
    ) -> Status {
        status::NOT_FOUND
    }

    fn open_world(
        &mut self,
        _creator: &crate::WorldCreator<'_>,
        _create: bool,
    ) -> crate::api::Result<u32> {
        Err(crate::api::Error::unsupported())
    }

    fn entity_world(&mut self, _entity: u128) -> Option<u32> {
        None
    }
}

/// `BETWEEN_TICKS` is only for a task that runs once at once on the global or exclusive
/// owner, `CONCURRENT` only for a background task, and unknown flags are refused.
#[test]
fn tasks_between_ticks_are_checked() {
    let host = crate::PluginHost::empty();
    let inner = &host.inner;
    let between = abi::scheduler::task_flag::BETWEEN_TICKS;
    let queue =
        |s: &abi::scheduler::TaskSpec, flags| Request::new(inner, s, flags).map(|r| r.queue);
    assert_eq!(
        queue(&spec(abi::owner::GLOBAL, 0, 0), between).ok(),
        Some(Queue::GlobalBetween)
    );
    assert_eq!(
        queue(&spec(abi::owner::EXCLUSIVE, 0, 0), between).ok(),
        Some(Queue::ExclusiveBetween)
    );
    assert_eq!(
        queue(&spec(abi::owner::EXCLUSIVE, 0, 0), 0).ok(),
        Some(Queue::Exclusive)
    );
    assert!(queue(&spec(abi::owner::EXCLUSIVE, 1, 0), between).is_err());
    assert!(queue(&spec(abi::owner::GLOBAL, 0, 1), between).is_err());
    assert!(queue(&spec(abi::owner::WORLD, 0, 0), between).is_err());
    assert!(queue(&spec(abi::owner::BACKGROUND, 0, 0), between).is_err());
    assert!(queue(&spec(abi::owner::GLOBAL, 0, 0), 4).is_err());
    let concurrent = abi::scheduler::task_flag::CONCURRENT;
    assert!(queue(&spec(abi::owner::GLOBAL, 0, 0), concurrent).is_err());
    assert!(queue(&spec(abi::owner::BACKGROUND, 5, 5), concurrent).is_ok());
}

/// Tasks between ticks wake the server once for all of them, and a run takes them all,
/// lending the worlds only when exclusive ones wait.
#[test]
fn tasks_between_ticks_wake_once_and_run_together() {
    let host = crate::PluginHost::empty();
    let inner = &host.inner;
    let wakes = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&wakes);
    inner.tasks.set_between_waker(Box::new(move || {
        counted.fetch_add(1, Ordering::Relaxed);
    }));
    let mut worlds = Lends::default();
    inner.tasks.run_between(inner, &mut worlds);
    assert_eq!(worlds.0, 0, "nothing waits: no world is lent");

    inner.tasks.push_between(Queue::ExclusiveBetween, task(1));
    inner.tasks.push_between(Queue::ExclusiveBetween, task(2));
    inner.tasks.push_between(Queue::GlobalBetween, task(3));
    assert_eq!(
        wakes.load(Ordering::Relaxed),
        1,
        "one wake for every waiting task"
    );
    assert!(inner.tasks.between_pending());
    inner.tasks.run_between(inner, &mut worlds);
    assert_eq!(
        worlds.0, 1,
        "the worlds are lent once for the exclusive tasks"
    );
    assert!(!inner.tasks.between_pending());
    for queue in [Queue::GlobalBetween, Queue::ExclusiveBetween] {
        assert!(
            inner.tasks.take_due(queue, u64::MAX).is_empty(),
            "every task ran"
        );
    }

    inner.tasks.push_between(Queue::GlobalBetween, task(4));
    assert_eq!(
        wakes.load(Ordering::Relaxed),
        2,
        "the next task wakes the server again"
    );
    inner.tasks.run_between(inner, &mut worlds);
    assert_eq!(worlds.0, 1, "global tasks alone lend no world");
}
