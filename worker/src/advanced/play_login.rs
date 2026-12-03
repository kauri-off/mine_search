use anyhow::{Context, bail, ensure};
use mc_protocol::{
    ser::{Deserialize, MAX_STRING_LENGTH, deserialize_string_with_max},
    varint::VarInt,
};

#[derive(Clone, Copy)]
pub(super) enum PlayLogin {
    V1_7,
    V1_12,
    V1_15,
    V1_16,
    V1_16_5,
    V1_18_2,
    V1_19,
    V1_20_1,
    V1_20_2,
    V1_20_6,
    V1_21_3,
    V26_1_2,
    V26_2,
}

impl PlayLogin {
    pub fn entity_id(self, mut input: &[u8]) -> anyhow::Result<i32> {
        let entity_id = i32::deserialize(&mut input)?;
        match self {
            Self::V1_7 | Self::V1_12 | Self::V1_15 => self.read_legacy(&mut input)?,
            Self::V1_16 | Self::V1_16_5 | Self::V1_18_2 | Self::V1_19 | Self::V1_20_1 => {
                self.read_with_registry(&mut input)?;
            }
            Self::V1_20_2 | Self::V1_20_6 | Self::V1_21_3 | Self::V26_1_2 | Self::V26_2 => {
                self.read_after_configuration(&mut input)?;
            }
        }
        ensure!(input.is_empty(), "unexpected bytes after Play login");
        Ok(entity_id)
    }

    fn read_legacy(self, input: &mut &[u8]) -> anyhow::Result<()> {
        let _game_mode = u8::deserialize(input)?;
        if matches!(self, Self::V1_7) {
            let _dimension = i8::deserialize(input)?;
        } else {
            let _dimension = i32::deserialize(input)?;
        }
        if matches!(self, Self::V1_15) {
            let _seed = i64::deserialize(input)?;
        } else {
            let _difficulty = u8::deserialize(input)?;
        }
        let _max_players = u8::deserialize(input)?;
        let _level_type = deserialize_string_with_max(input, 16)?;
        if matches!(self, Self::V1_15) {
            let _view_distance = VarInt::read_sync(input)?;
        }
        if !matches!(self, Self::V1_7) {
            let _reduced_debug = bool::deserialize(input)?;
        }
        if matches!(self, Self::V1_15) {
            let _show_death_screen = bool::deserialize(input)?;
        }
        Ok(())
    }

    fn read_with_registry(self, input: &mut &[u8]) -> anyhow::Result<()> {
        if !matches!(self, Self::V1_16) {
            let _hardcore = bool::deserialize(input)?;
        }
        let _game_mode = i8::deserialize(input)?;
        let _previous_game_mode = i8::deserialize(input)?;
        skip_level_names(self, input)?;
        skip_named_compound(self, input)?;
        match self {
            Self::V1_16_5 | Self::V1_18_2 => skip_named_compound(self, input)?,
            _ => skip_identifier(self, input)?,
        }
        skip_identifier(self, input)?;
        let _seed = i64::deserialize(input)?;
        if matches!(self, Self::V1_16) {
            let _max_players = u8::deserialize(input)?;
        } else {
            let _max_players = VarInt::read_sync(input)?;
        }
        let _view_distance = VarInt::read_sync(input)?;
        if matches!(self, Self::V1_18_2 | Self::V1_19 | Self::V1_20_1) {
            let _simulation_distance = VarInt::read_sync(input)?;
        }
        let _reduced_debug = bool::deserialize(input)?;
        let _show_death_screen = bool::deserialize(input)?;
        let _debug_world = bool::deserialize(input)?;
        let _flat_world = bool::deserialize(input)?;
        if matches!(self, Self::V1_19 | Self::V1_20_1) {
            skip_last_death_location(self, input)?;
        }
        if matches!(self, Self::V1_20_1) {
            let _portal_cooldown = VarInt::read_sync(input)?;
        }
        Ok(())
    }

    fn read_after_configuration(self, input: &mut &[u8]) -> anyhow::Result<()> {
        let _hardcore = bool::deserialize(input)?;
        skip_level_names(self, input)?;
        let _max_players = VarInt::read_sync(input)?;
        let _view_distance = VarInt::read_sync(input)?;
        let _simulation_distance = VarInt::read_sync(input)?;
        let _reduced_debug = bool::deserialize(input)?;
        let _show_death_screen = bool::deserialize(input)?;
        let _limited_crafting = bool::deserialize(input)?;

        if matches!(self, Self::V1_20_2) {
            skip_identifier(self, input)?;
        } else {
            ensure!(
                VarInt::read_sync(input)?.0 >= 0,
                "negative dimension type ID"
            );
        }
        skip_identifier(self, input)?;
        let _seed = i64::deserialize(input)?;
        let _game_mode = i8::deserialize(input)?;
        let _previous_game_mode = i8::deserialize(input)?;
        let _debug_world = bool::deserialize(input)?;
        let _flat_world = bool::deserialize(input)?;
        skip_last_death_location(self, input)?;
        let _portal_cooldown = VarInt::read_sync(input)?;
        if matches!(self, Self::V1_21_3 | Self::V26_1_2 | Self::V26_2) {
            let _sea_level = VarInt::read_sync(input)?;
        }
        if matches!(self, Self::V26_2) {
            let _online_mode = bool::deserialize(input)?;
        }
        if !matches!(self, Self::V1_20_2) {
            let _enforces_secure_chat = bool::deserialize(input)?;
        }
        Ok(())
    }
}

fn skip_identifier(format: PlayLogin, input: &mut &[u8]) -> anyhow::Result<()> {
    let identifier = deserialize_string_with_max(input, MAX_STRING_LENGTH)?;
    let (namespace, path) = identifier
        .split_once(':')
        .unwrap_or(("", identifier.as_str()));
    let valid_namespace_char = |byte: u8| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-' | b'.')
    };
    ensure!(
        (!matches!(format, PlayLogin::V26_1_2 | PlayLogin::V26_2) || namespace != "..")
            && namespace.bytes().all(valid_namespace_char)
            && path
                .bytes()
                .all(|byte| valid_namespace_char(byte) || byte == b'/'),
        "invalid dimension identifier"
    );
    Ok(())
}

fn skip_level_names(format: PlayLogin, input: &mut &[u8]) -> anyhow::Result<()> {
    let count = usize::try_from(VarInt::read_sync(input)?.0)?;
    ensure!(count <= input.len(), "invalid dimension name count");
    for _ in 0..count {
        skip_identifier(format, input)?;
    }
    Ok(())
}

fn skip_last_death_location(format: PlayLogin, input: &mut &[u8]) -> anyhow::Result<()> {
    if bool::deserialize(input)? {
        skip_identifier(format, input)?;
        let _block_pos = i64::deserialize(input)?;
    }
    Ok(())
}

fn skip_named_compound(format: PlayLogin, input: &mut &[u8]) -> anyhow::Result<()> {
    ensure!(u8::deserialize(input)? == 10, "expected NBT compound");
    if matches!(format, PlayLogin::V1_16 | PlayLogin::V1_16_5) {
        skip_nbt_string(input)?;
    } else {
        let length = usize::from(u16::deserialize(input)?);
        skip_bytes(input, length)?;
    }
    skip_nbt_payload(input, 10, 0)
}

pub(super) fn validate_nbt_component(mut input: &[u8]) -> anyhow::Result<()> {
    let tag = u8::deserialize(&mut input)?;
    ensure!(matches!(tag, 8..=10), "invalid NBT component tag");
    skip_nbt_payload(&mut input, tag, 0)?;
    ensure!(input.is_empty(), "unexpected data after NBT component");
    Ok(())
}

fn skip_nbt_payload(input: &mut &[u8], tag: u8, depth: usize) -> anyhow::Result<()> {
    let size = match tag {
        1 => 1,
        2 => 2,
        3 | 5 => 4,
        4 | 6 => 8,
        7 | 11 | 12 => {
            let count = usize::try_from(i32::deserialize(input)?)?;
            let width = match tag {
                7 => 1,
                11 => 4,
                _ => 8,
            };
            count
                .checked_mul(width)
                .context("invalid NBT array length")?
        }
        8 => return skip_nbt_string(input),
        9 => {
            ensure!(depth <= 512, "NBT nesting exceeds 512");
            let element = u8::deserialize(input)?;
            let count = usize::try_from(i32::deserialize(input)?)?;
            ensure!(
                element <= 12 && (element != 0 || count == 0) && count <= input.len(),
                "invalid NBT list"
            );
            for _ in 0..count {
                skip_nbt_payload(input, element, depth + 1)?;
            }
            return Ok(());
        }
        10 => {
            ensure!(depth <= 512, "NBT nesting exceeds 512");
            loop {
                let field = u8::deserialize(input)?;
                if field == 0 {
                    return Ok(());
                }
                skip_nbt_string(input)?;
                skip_nbt_payload(input, field, depth + 1)?;
            }
        }
        _ => bail!("invalid NBT tag {tag}"),
    };
    skip_bytes(input, size)
}

fn skip_nbt_string(input: &mut &[u8]) -> anyhow::Result<()> {
    let length = usize::from(u16::deserialize(input)?);
    let (mut value, remaining) = input
        .split_at_checked(length)
        .context("truncated NBT string")?;
    while let Some((&head, rest)) = value.split_first() {
        let length = match head {
            0x00..=0x7f => 0,
            0xc0..=0xdf => 1,
            0xe0..=0xef => 2,
            _ => bail!("invalid NBT string lead byte"),
        };
        let (continuation, tail) = rest
            .split_at_checked(length)
            .context("truncated NBT string character")?;
        ensure!(
            continuation.iter().all(|byte| byte & 0xc0 == 0x80),
            "invalid NBT string continuation byte"
        );
        value = tail;
    }
    *input = remaining;
    Ok(())
}

fn skip_bytes(input: &mut &[u8], length: usize) -> anyhow::Result<()> {
    let (_, remaining) = input.split_at_checked(length).context("truncated NBT")?;
    *input = remaining;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_registry_decoders_skip_the_root_name() {
        let registry = &b"\x0a\x00\x02\xc2X\x00"[..];
        assert!(skip_named_compound(PlayLogin::V1_16_5, &mut &*registry).is_err());
        for format in [PlayLogin::V1_18_2, PlayLogin::V1_19, PlayLogin::V1_20_1] {
            let mut input = registry;
            skip_named_compound(format, &mut input).unwrap();
            assert!(input.is_empty());
        }
    }
}
