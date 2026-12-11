//! Event records of the server's operator tools: maintenance mode, restarts, backups and chunk
//! pregeneration (`/soulshale`).

use crate::prelude::*;

decl! {
    types {}
    consts {}
    structs {
        /// Since 1.9. `SERVER_MAINTENANCE`.
        pub struct MaintenanceEvent {
            /// Header; cancellable: the mode stays as it is.
            pub header: EventHeader,
            /// Whether maintenance mode turns on (off: false).
            pub on: Bool,
            /// The reason (plain text; empty for none).
            pub reason: Str,
        }
        /// Since 1.9. `SERVER_RESTART_SCHEDULE` and `SERVER_RESTART_CANCEL`.
        pub struct RestartEvent {
            /// Header; cancellable for `SERVER_RESTART_SCHEDULE`: no restart is scheduled.
            pub header: EventHeader,
            /// Seconds until the restart (`SERVER_RESTART_CANCEL`: those that were left).
            pub seconds: u32,
            /// The reason (plain text; empty for none).
            pub reason: Str,
        }
        /// Since 1.9. `SERVER_BACKUP_START` and `SERVER_BACKUP_FINISH`.
        pub struct BackupEvent {
            /// Header; cancellable for `SERVER_BACKUP_START`: no backup is made.
            pub header: EventHeader,
            /// The archive (`SERVER_BACKUP_FINISH`); empty until then and when it failed.
            pub path: Str,
            /// Whether the archive was written (`SERVER_BACKUP_FINISH`).
            pub ok: Bool,
        }
        /// Since 1.9. `WORLD_PREGEN_START` and `WORLD_PREGEN_FINISH`.
        pub struct PregenEvent {
            /// Header; cancellable for `WORLD_PREGEN_START`: nothing is generated.
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// Chunk X of the center.
            pub center_x: i32,
            /// Chunk Z of the center.
            pub center_z: i32,
            /// Radius in chunks: the square of `2 * radius + 1` chunks on each side.
            pub radius: i32,
            /// Chunks done (`WORLD_PREGEN_FINISH`; at the start those done before a restart).
            pub chunks: u64,
            /// Whether every chunk is done (`WORLD_PREGEN_FINISH`; false when cancelled).
            pub finished: Bool,
        }
        /// Since 1.9. `PLAYER_VANISH` (reserved, never sent).
        pub struct VanishEvent {
            /// Header; cancellable: the player stays as it is.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// Whether it vanishes (false: it is shown again).
            pub vanished: Bool,
        }
    }
}
