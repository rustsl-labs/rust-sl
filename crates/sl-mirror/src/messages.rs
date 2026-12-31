//! GeneratedNetworkCode.cs, NetworkMessages.cs, NetworkMessageId.cs and Extensions.cs.
use crate::{
    Error, NetworkReader, NetworkWriter, Quaternion, Result, Vector3, WireRead, WireWrite,
};

/// Of the text in UTF-16. The names of messages are known when this is compiled, and so are their hashes: use it in a `const` block.
pub const fn stable_hash(text: &str) -> i32 {
    const fn add(hash: i32, unit: u32) -> i32 {
        hash.wrapping_mul(31).wrapping_add(unit as i32)
    }
    let bytes = text.as_bytes();
    let (mut hash, mut i) = (23i32, 0);
    while i < bytes.len() {
        let first = bytes[i] as u32;
        let (length, mut c) = match first {
            0..0x80 => (1, first),
            0x80..0xe0 => (2, first & 0x1f),
            0xe0..0xf0 => (3, first & 0xf),
            _ => (4, first & 7),
        };
        let end = i + length;
        i += 1;
        while i < end {
            c = c << 6 | (bytes[i] & 0x3f) as u32;
            i += 1;
        }
        hash = if c < 0x10000 {
            add(hash, c)
        } else {
            add(add(hash, 0xd800 + ((c - 0x10000) >> 10)), 0xdc00 + ((c - 0x10000) & 0x3ff))
        };
    }
    hash
}
pub const fn message_id(full_type_name: &str) -> u16 {
    stable_hash(full_type_name) as u16
}

/// read/write handle the body only. pack/unpack also handle the LE message ID.
pub trait NetworkMessage<'a>: Sized {
    const FULL_NAME: &'static str;
    fn write(&self, w: &mut NetworkWriter) -> Result<()>;
    fn read(r: &mut NetworkReader<'a>) -> Result<Self>;
    fn id() -> u16 {
        const { message_id(Self::FULL_NAME) }
    }
    fn pack(&self, w: &mut NetworkWriter) -> Result<()> {
        w.write_u16(Self::id());
        self.write(w)
    }
    fn unpack(r: &mut NetworkReader<'a>) -> Result<Self> {
        if r.read_u16()? != Self::id() {
            return Err(Error::Invalid("unexpected message id"));
        }
        Self::read(r)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SceneOperation {
    #[default]
    Normal = 0,
    LoadAdditive = 1,
    UnloadAdditive = 2,
}
impl WireWrite for SceneOperation {
    fn write_to(&self, w: &mut NetworkWriter) -> Result<()> {
        w.write_u8(*self as u8);
        Ok(())
    }
}
impl<'a> WireRead<'a> for SceneOperation {
    fn read_from(r: &mut NetworkReader<'a>) -> Result<Self> {
        match r.read_u8()? {
            0 => Ok(Self::Normal),
            1 => Ok(Self::LoadAdditive),
            2 => Ok(Self::UnloadAdditive),
            _ => Err(Error::Invalid("unknown scene operation")),
        }
    }
}

macro_rules! empty_messages {
    ($($name:ident),+) => {$(
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
        pub struct $name;
        impl<'a> NetworkMessage<'a> for $name {
            const FULL_NAME: &'static str = concat!("Mirror.", stringify!($name));
            fn write(&self, _: &mut NetworkWriter) -> Result<()> { Ok(()) }
            fn read(_: &mut NetworkReader<'a>) -> Result<Self> { Ok(Self) }
        }
    )+}
}
empty_messages!(
    TimeSnapshotMessage,
    ReadyMessage,
    NotReadyMessage,
    AddPlayerMessage,
    ObjectSpawnStartedMessage,
    ObjectSpawnFinishedMessage
);

// Keep read and write order in one declaration, like the Mirror weaver.
macro_rules! message {
    ($name:ident $(<$lt:lifetime>)? { $($field:ident:$ty:ty),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Default)]
        pub struct $name $(<$lt>)? { $(pub $field: $ty),+ }
        impl<'a> NetworkMessage<'a> for $name $(<$lt>)? {
            const FULL_NAME: &'static str = concat!("Mirror.", stringify!($name));
            fn write(&self, w: &mut NetworkWriter) -> Result<()> {
                $(self.$field.write_to(w)?;)+
                Ok(())
            }
            fn read(r: &mut NetworkReader<'a>) -> Result<Self> {
                Ok(Self { $($field: r.read()?),+ })
            }
        }
    }
}
message!(SceneMessage<'a> {
    scene_name: Option<&'a str>,
    scene_operation: SceneOperation,
    custom_handling: bool,
});
message!(CommandMessage<'a> {
    net_id: u32,
    component_index: u8,
    function_hash: u16,
    payload: Option<&'a [u8]>,
});
message!(RpcMessage<'a> {
    net_id: u32,
    component_index: u8,
    function_hash: u16,
    payload: Option<&'a [u8]>,
});
message!(SpawnMessage<'a> {
    net_id: u32,
    is_local_player: bool,
    is_owner: bool,
    scene_id: u64,
    asset_id: u32,
    position: Vector3,
    rotation: Quaternion,
    scale: Vector3,
    payload: Option<&'a [u8]>,
});
message!(ChangeOwnerMessage {
    net_id: u32,
    is_owner: bool,
    is_local_player: bool
});
message!(ObjectDestroyMessage { net_id: u32 });
message!(ObjectHideMessage { net_id: u32 });
message!(EntityStateMessage<'a> { net_id: u32, payload: Option<&'a [u8]> });
message!(NetworkPingMessage { local_time: f64 });
message!(NetworkPongMessage { local_time: f64 });
