//! Bounded, read-only protobuf wire parsing for the explicitly mapped fields.
//! Unknown length-delimited values are skipped, never guessed to be text.

const MAX_FIELDS: usize = 4096;

#[derive(Clone, Copy)]
enum Value<'a> {
    Number(u64),
    Bytes(&'a [u8]),
    Fixed,
}

pub(super) struct Message<'a>(Vec<(u32, Value<'a>)>);

fn varint(input: &mut &[u8]) -> Result<u64, String> {
    let mut value = 0;
    for shift in (0..70).step_by(7) {
        let (&byte, rest) = input.split_first().ok_or("Truncated protobuf varint")?;
        *input = rest;
        if shift == 63 && byte > 1 {
            return Err("Overflowing protobuf varint".into());
        }
        value |= u64::from(byte & 127) << shift;
        if byte < 128 {
            return Ok(value);
        }
    }
    Err("Overflowing protobuf varint".into())
}

fn take<'a>(input: &mut &'a [u8], size: usize) -> Result<&'a [u8], String> {
    if size > input.len() {
        return Err("Truncated protobuf field".into());
    }
    let (value, rest) = input.split_at(size);
    *input = rest;
    Ok(value)
}

impl<'a> Message<'a> {
    pub(super) fn parse(mut input: &'a [u8]) -> Result<Self, String> {
        let mut fields = Vec::new();
        while !input.is_empty() {
            if fields.len() >= MAX_FIELDS {
                return Err("Protobuf message exceeds the field limit".into());
            }
            let key = varint(&mut input)?;
            let number = key >> 3;
            if number == 0 || number > 0x1fff_ffff {
                return Err("Invalid protobuf field number".into());
            }
            let value = match key & 7 {
                0 => Value::Number(varint(&mut input)?),
                2 => {
                    let size = usize::try_from(varint(&mut input)?)
                        .map_err(|_| "Protobuf field exceeds the size limit")?;
                    Value::Bytes(take(&mut input, size)?)
                }
                wire @ (1 | 5) => {
                    take(&mut input, if wire == 1 { 8 } else { 4 })?;
                    Value::Fixed
                }
                _ => return Err("Unsupported protobuf wire type".into()),
            };
            fields.push((number as u32, value));
        }
        Ok(Self(fields))
    }

    fn one(&self, number: u32) -> Result<Option<Value<'a>>, String> {
        let mut values = self.0.iter().filter(|(key, _)| *key == number);
        let value = values.next().map(|(_, value)| *value);
        if values.next().is_some() {
            return Err("Duplicate singular protobuf field".into());
        }
        Ok(value)
    }

    pub(super) fn number(&self, field: u32) -> Result<u64, String> {
        match self.one(field)? {
            Some(Value::Number(value)) => Ok(value),
            None => Ok(0),
            _ => Err("Expected a protobuf number".into()),
        }
    }

    pub(super) fn bytes(&self, field: u32) -> Result<Option<&'a [u8]>, String> {
        match self.one(field)? {
            Some(Value::Bytes(value)) => Ok(Some(value)),
            None => Ok(None),
            _ => Err("Expected a protobuf message or string".into()),
        }
    }

    pub(super) fn text(&self, field: u32) -> Result<&'a str, String> {
        std::str::from_utf8(self.bytes(field)?.unwrap_or_default())
            .map_err(|_| "Invalid UTF-8 in protobuf text".into())
    }

    pub(super) fn message(&self, field: u32) -> Result<Self, String> {
        Self::parse(self.bytes(field)?.unwrap_or_default())
    }

    pub(super) fn repeated(&self, field: u32) -> Result<Vec<&'a [u8]>, String> {
        self.0
            .iter()
            .filter(|(key, _)| *key == field)
            .map(|(_, value)| match value {
                Value::Bytes(bytes) => Ok(*bytes),
                _ => Err("Expected a repeated protobuf message or string".into()),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_truncated_overflowing_and_ambiguous_fields() {
        for bytes in [
            vec![0],
            vec![0x80],
            vec![0x0a, 2, 1],
            vec![0x0b],
            vec![8, 255, 255, 255, 255, 255, 255, 255, 255, 255, 2],
            vec![9, 0],
            vec![13, 0],
            [8, 0].repeat(MAX_FIELDS + 1),
        ] {
            assert!(Message::parse(&bytes).is_err(), "{bytes:?}");
        }
        assert!(Message::parse(&[8, 1, 8, 2]).unwrap().number(1).is_err());
        assert!(Message::parse(&[10, 1, 255]).unwrap().text(1).is_err());
        assert!(Message::parse(&[8, 1]).unwrap().message(1).is_err());
        assert!(Message::parse(&[10, 0]).unwrap().number(1).is_err());
    }
}
