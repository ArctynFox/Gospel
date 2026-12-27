use encoding_rs::SHIFT_JIS;
use std::fs::File;
use std::io::{self, Read, Write};
use std::num::ParseIntError;
use std::path::Path;

///parse an arbitrary length u16 from a char array given the starting index
///
///return the tuple of `(value, length)`
pub fn parse_u16_from_chars(
    char_array: &[char],
    start_index: u16,
) -> Result<(u16, usize), ParseIntError> {
    let mut end_index = start_index;

    //find the end of the number
    while end_index < char_array.len() as u16 && char_array[end_index as usize].is_ascii_digit() {
        end_index += 1;
    }

    //concatenate the chars of the number subset into a string
    let values: String = char_array[start_index as usize..end_index as usize]
        .iter()
        .collect();

    //parse the string as a u16
    Ok((values.parse::<u16>()?, values.len()))
}

/// Decodes a given byte buffer encoded in CP932 into a String.
pub fn decode_string(buffer: &Vec<u8>) -> io::Result<String> {
    let (decoded, _, error) = SHIFT_JIS.decode(buffer);
    if error {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Error during decoding string. Bytes: {buffer:?}")
        ));
    }

    Ok(decoded.into_owned())
}

///parse a string from the current position in a given buffer, ending at the given byte.
///
/// Returns the String or an error if there was an unexpected EOF or the given reader had a length of 0.
pub fn parse_string_until_byte<R: Read>(reader: &mut R, end_byte: u8) -> io::Result<String> {
    let mut buffer = Vec::new();
    let mut byte = [0u8; 1];

    //read bytes from starting position until the given end_byte
    loop {
        let n = reader.read(&mut byte)?;
        if n == 0 {
            break;
        }
        if byte[0] == end_byte {
            break;
        }
        buffer.push(byte[0]);
    }

    decode_string(&buffer)
}

///Parses a string from the given reader's current position to `0x00`.
///
/// Returns the String or an error if the parse failed.
pub fn parse_string_until_null_byte<R: Read>(reader: &mut R) -> io::Result<String> {
    parse_string_until_byte(reader, b'\0')
}

/// Encodes a string into a byte array using CP932 encoding.
pub fn encode_string(s: &str) -> io::Result<Vec<u8>> {
    let mut utf8 = [0; 4];
    s.chars().enumerate()
        .map(|(index, char)| {
        let (encoded_char, _, has_encoding_error) = SHIFT_JIS.encode(char.encode_utf8(&mut utf8));
            if has_encoding_error {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Unrepresentable character {char:?} at index {index:?}")
                ))
            }
            Ok(encoded_char.into_owned())
    })
        .try_fold(Vec::new(), |mut bytes, next| {
            bytes.extend(next?);
            Ok(bytes)
        })
}

/// Writes an array of bytes to a buffer, followed by a null byte, and return the address of the first byte written
pub fn write_bytes_to_buffer(buffer: &mut Vec<u8>, bytes: Vec<u8>) -> io::Result<u16> {
    if buffer.len() > u16::MAX as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("String offset {} exceeds 16-bit addressing limit 65535.", buffer.len())
        ));
    }
    let address = buffer.len() as u16;
    buffer.extend_from_slice(&bytes);
    buffer.push(0);

    Ok(address)
}

/// Gets the filename of the file at the given path.
pub fn get_file_name(filepath: &str) -> Option<&str> {
    Path::new(filepath)
        .file_name()
        .and_then(|f| f.to_str())
        .map(|filename| filename.split('.').next().unwrap_or(filename))
}

/// Writes the given data to the given filename, appending the given extension.
pub fn write_data_to_file(file_name: String, file_extension: String, data: &[u8]) {
    let mut file = File::create(format!("{file_name}.{file_extension}"))
        .unwrap_or_else(|e| panic!("Error creating file: {e}"));
    file.write_all(data)
        .unwrap_or_else(|e| panic!("Error writing to file: {e}"));
    file.flush()
        .unwrap_or_else(|e| panic!("Error saving file: {e}"));
}

/// Writes the given data to the given filename, adding the .json extension.
pub fn write_json_to_file(file_name: String, data: &[u8]) {
    write_data_to_file(file_name, "json".to_string(), &data);
}

/// Writes the given data to the given filename, adding the ._dt extension.
pub fn write_dt_to_file(file_name: String, data: &[u8]) {
    write_data_to_file(file_name, "_dt".to_string(), &data);
}

//NOTE: tests

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_u16_from_chars_can_parse_ascii_characters() {
        let test_string: Vec<char> = "af-fs#241Fawx".chars().collect();
        let start_index = 6;
        let value = parse_u16_from_chars(&test_string, start_index).expect("u16 should be parseable from input string");
        assert_eq!(value, (241, 3));
    }

    #[test]
    fn parse_u16_from_chars_can_parse_cp932_japanese_characters() {
        let test_string: Vec<char> = "何とか#241Fうんたらかんたら".chars().collect();
        let start_index = 4;
        let value = parse_u16_from_chars(&test_string, start_index).expect("u16 should be parseable from input string");
        assert_eq!(value, (241, 3));
    }

    #[test]
    fn cp932_decode_fails_for_invalid_byte_data() {
        let err = decode_string(&vec![0x82])
            .expect_err("0x82 is a CP932 leading byte and needs a trailing byte.");

        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn cp932_encode_fails_for_invalid_string_data() {
        let err = encode_string("🧪")
            .expect_err("Emojis are not valid characters in CP932.");

        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn cp932_round_trip() {
        let test_string = "なんといっても日本語だぜ/No matter what you say, it's English";
        let test_encoded = encode_string(test_string).expect("Encoded string should be valid");
        let test_decoded = decode_string(&test_encoded).expect("Decoded string should be valid");
        assert_eq!(test_string, test_decoded);
    }
}
