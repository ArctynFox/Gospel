use indicatif::{ProgressBar, ProgressStyle};
use serde::{Deserialize, Serialize};
use std::fs;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom}; //CP932 compatible
use std::process;

use crate::util;

const BYTE_END_OF_STRING: u8 = 0x00;
const BYTE_END_OF_LINE: u8 = 0x01;
const BYTE_END_OF_PAGE: u8 = 0x02;
const BYTE_WAIT_FOR_INPUT: u8 = 0x03;
const BYTE_COLOR_CHANGE: u8 = 0x07;
const BYTE_FORMATTING_CHANGE: u8 = b'#';
const BYTE_IMAGE: u8 = b'F';
const BYTE_IMAGE_X_POS: u8 = b'x';
const BYTE_IMAGE_Y_POS: u8 = b'y';

const JSON_FORMATTING_CHANGE_OPEN: char = '<';
const JSON_FORMATTING_CHANGE_SEPARATOR: char = ':';
const JSON_FORMATTING_SIZE_CHANGE: char = 'S';
const JSON_FORMATTING_RUBY: char = 'R';
const JSON_FORMATTING_COLOR: char = 'C';
const JSON_FORMATTING_CHANGE_CLOSE: char = '>';

#[derive(Serialize, Deserialize)]
struct Book {
    id: u16,
    name: String,
    pages: Vec<Page>,
}

#[derive(Serialize, Deserialize)]
struct Image {
    x: Option<u16>,
    y: Option<u16>,
    face_id: Option<u16>
}

#[derive(Serialize, Deserialize)]
struct Page {
    id: u8,
    image: Image,
    lines: Vec<Line>,
}

#[derive(Serialize, Deserialize)]
struct Line {
    id: u8,
    text: String,
}

pub fn convert_t_book_to_json_file(input_path: String) {
    let file_name = util::get_file_name(&input_path)
        .unwrap_or_else(|| panic!("Error getting file name for {input_path}"))
        .to_string();

    let table_data = parse_from_file(&input_path)
        .unwrap_or_else(|e| panic!("Error parsing json file {input_path}: {e}"));

    util::write_json_to_file(file_name, &table_data.into_bytes());
}

pub fn convert_json_to_t_book(input_path: String) {
    let json_data = fs::read_to_string(&input_path)
        .unwrap_or_else(|e| panic!("Error reading json file {input_path}: {e}"));
    let books: Vec<Book> = serde_json::from_str(&json_data)
        .unwrap_or_else(|e| panic!("Error parsing json file {input_path}: {e}"));

    let dt_data = books_to_byte_data(books)
        .map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("Error converting parsed json to byte data for {input_path}:\n\t{e}"),
            )
        })
        .unwrap();

    let file_name = util::get_file_name(&input_path)
        .unwrap_or_else(|| panic!("Error getting file name for {input_path}"))
        .to_string();

    util::write_dt_to_file(file_name, &dt_data);
}

//-----START Helper functions-----
fn get_json_formatter_prefix(formatting_char: char) -> String {
    format!("{}{}{}",
        JSON_FORMATTING_CHANGE_OPEN,
        formatting_char,
        JSON_FORMATTING_CHANGE_SEPARATOR
    )
}

fn get_json_formatter(formatting_char: char, values: &[&str]) -> String {
    format!("{}{}{}",
            get_json_formatter_prefix(formatting_char),
            values.join(";"),
            JSON_FORMATTING_CHANGE_CLOSE)
}
//-----END Helper functions-----

//NOTE: code for converting from _dt to json-------------------------------------------------------

//enum for the status of the current book
enum ReadStatus {
    Continue,
    EndPage,
    EndBook,
}

fn read_line(file: &mut File, page: &mut Page, line_id: u8) -> io::Result<(Line, ReadStatus)> {
    let mut line = Line {
        id: line_id,
        text: String::new(),
    };

    //byte address of the start of the line
    let address_bytes: [u8; 2] = (file.stream_position()? as u16).to_le_bytes();

    //get the string data of the line.
    let (line_string_unformatted, read_status) = parse_line_bytes(file)
        .map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("in line {}: {e}", line.id),
            )
        })?;

    let line_chars_unformatted: Vec<char> = line_string_unformatted.chars().collect();

    let mut i = 0;
    while i < line_chars_unformatted.len() {
        let c: char = line_chars_unformatted[i];
        match c {
            '\u{0003}' => {}
            '\u{07}' => {
                let color_operand = line_chars_unformatted.get(i + 1).copied().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("in line {}: color opcode is missing an operand", line.id)
                    )
                })?;
                let color = (color_operand as u8).to_string();
                line.text.push_str(&get_json_formatter(
                        JSON_FORMATTING_COLOR,
                        &[color.as_str()]
                    ));
                i += 1;
            }
            '\u{0023}' => {
                let length = handle_formatting(
                    page,
                    &mut line,
                    &line_chars_unformatted,
                    &address_bytes,
                    i as u16 + 1,
                )?;
                i += length;
            }
            _ => line.text.push(c),
        }

        i += 1;
    }

    Ok((line, read_status))
}

//read the line of the file byte by byte to check for byte commands that the game uses
fn parse_line_bytes(reader: &mut File) -> io::Result<(String, ReadStatus)> {
    let mut buffer = Vec::new();
    let mut byte = [0u8; 1];

    //read bytes from starting position until an end of line, page, book, or file occurs
    loop {
        let n = reader.read(&mut byte).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("Error reading line bytes: {e}"),
            )
        })?;
        //end of file
        if n == 0 {
            return Ok((util::decode_string(&buffer)?, ReadStatus::EndBook));
        }
        //end of book
        if byte[0] == BYTE_END_OF_STRING {
            return Ok((util::decode_string(&buffer)?, ReadStatus::EndBook));
        }
        //end of line
        if byte[0] == BYTE_END_OF_LINE {
            return Ok((util::decode_string(&buffer)?, ReadStatus::Continue));
        }
        //end of page
        if byte[0] == BYTE_END_OF_PAGE {
            return Ok((util::decode_string(&buffer)?, ReadStatus::EndPage));
        }
        buffer.push(byte[0]);
    }
}

//check the formatting information and handle it appropriately, then return the length of what was
//read so that the segment can be skipped past in the calling function
fn handle_formatting(
    page: &mut Page,
    line: &mut Line,
    line_chars_unformatted: &[char],
    address_bytes: &[u8; 2],
    start_index: u16,
) -> io::Result<usize> {
    if line_chars_unformatted[start_index as usize] == BYTE_IMAGE as char {
        page.image.face_id = Some(0xFFF);
        return Ok(1);
    }

    let (value, length) = util::parse_u16_from_chars(line_chars_unformatted, start_index).unwrap();

    match line_chars_unformatted[start_index as usize + length] {
        //F, image/face id
        '\u{0046}' => {
            page.image.face_id = Some(value);
            Ok(length + 1)
        }
        //S, text size
        '\u{0053}' => {
            line.text.push_str(&get_json_formatter(
                JSON_FORMATTING_SIZE_CHANGE,
                &[value.to_string().as_str()]
            ));
            Ok(2)
        }
        //R, ruby, only used in JP
        '\u{0052}' => {
            util::parse_u16_from_chars(line_chars_unformatted, start_index).unwrap();
            let (ruby_text, k_length) =
                read_substring_until_hash(line_chars_unformatted, start_index + length as u16 + 1);
            line.text.push_str(&get_json_formatter(
                        JSON_FORMATTING_RUBY,
                        &[value.to_string().as_str(), ruby_text.as_str()]
            ));
            Ok(length + k_length + 1)
        }
        //x position of face/image
        '\u{0078}' => {
            page.image.x = Some(value);
            Ok(length + 1)
        }
        //y position of face/image
        '\u{0079}' => {
            page.image.y = Some(value);
            Ok(length + 1)
        }
        _ => panic!(
            "Expected a known formatting type in string but received '#...{}' with line starting at {:02X} {:02X}",
            line_chars_unformatted[start_index as usize + length + 1],
            address_bytes[0],
            address_bytes[1]
        ),
    }
}

//read a substring of the chars list until the '#' character
//return tuple (substring, length)
fn read_substring_until_hash(chars: &[char], start_index: u16) -> (String, usize) {
    let mut ruby_string: String = String::new();
    let mut length: usize = 0;
    for i in start_index as usize..chars.len() {
        if chars[i] == BYTE_FORMATTING_CHANGE as char {
            length += 1;
            return (ruby_string, length);
        } else {
            ruby_string.push(chars[i]);
            length += 1;
        }
    }
    return (ruby_string, length);
}

/// Read all the lines for one page out and add them to a page.
///
/// Return a result of a tuple with the page and a bool determining whether the book is done.
fn read_page(file: &mut File, page_id: u8) -> io::Result<(Page, bool)> {
    let mut page = Page {
        id: page_id,
        image: Image {
            x: None,
            y: None,
            face_id: None
        },
        lines: Vec::new(),
    };
    let mut line_id = 0;

    loop {
        //read a line in
        let (line, status) = read_line(file, &mut page, line_id)?;
        //add it as a page in the book
        page.lines.push(line);
        line_id += 1;

        //check the status returned by read_line to see if it was end of page or end of file
        match status {
            ReadStatus::Continue => {}
            ReadStatus::EndPage => return Ok((page, false)),
            ReadStatus::EndBook => return Ok((page, true)),
        }
    }
}

//loop through and read all of the pages of a book, return the resulting book
fn read_book(file: &mut File, book_id: u16, title: String) -> io::Result<Book> {
    let mut book = Book {
        id: book_id,
        name: title,
        pages: Vec::new(),
    };
    let mut page_id = 0;

    loop {
        let (page, book_done) = read_page(file, page_id)?;
        book.pages.push(page);
        page_id += 1;
        if book_done {
            break;
        }
    }

    Ok(book)
}

//parse the given bookXX file into json
fn parse_from_file(path: &str) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut addr_bytes = [0u8; 2];
    file.read_exact(&mut addr_bytes)?;
    let addr_first = u16::from_le_bytes(addr_bytes);

    let style = ProgressStyle::default_bar()
        .template("[{bar:40.cyan/blue}] {prefix} {pos}/{len}")
        .unwrap()
        .progress_chars("█🮆🮅🮄▀🮃🮂▔ ");
    let bar = ProgressBar::new((addr_first as u64 - 2) / 4).with_style(style);

    let mut books = Vec::new();
    let mut index = 0u16;
    let mut book_id = 0;

    while index != addr_first {
        //seek to the current book's name pointer
        file.seek(SeekFrom::Start(index as u64))?;
        //read the name address value from the pointer
        file.read_exact(&mut addr_bytes)?;
        let name_addr = u16::from_le_bytes(addr_bytes);
        //read the content address value from the next pointer
        file.read_exact(&mut addr_bytes)?;
        let content_addr = u16::from_le_bytes(addr_bytes);

        //seek to the name
        file.seek(SeekFrom::Start(name_addr as u64))?;
        let title = util::parse_string(&mut file)?;
        //seek to the content
        file.seek(SeekFrom::Start(content_addr as u64))?;
        let book = read_book(&mut file, book_id, title)?;
        books.push(book);

        index += 4;
        book_id += 1;
        bar.inc(1);
    }

    serde_json::to_string_pretty(&books).map_err(io::Error::other)
}

//NOTE: code for converting from json to _dt-------------------------------------------------------
fn books_to_byte_data(books: Vec<Book>) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut book_addresses: Vec<u16> = Vec::new();

    let book_count = books.len();
    let book_header_length = 4 * book_count;

    //reserve the item address space
    bytes.resize(book_header_length, 0);

    //set up the progress bar
    let style = ProgressStyle::default_bar()
        .template("[{bar:40.cyan/blue}] {prefix} {pos}/{len}")
        .unwrap()
        .progress_chars("█🮆🮅🮄▀🮃🮂▔ ");
    let bar = ProgressBar::new(book_count as u64).with_style(style);

    for book in books {
        if bytes.len() > u16::MAX as usize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "t_book byte buffer exceeds 16-bit addressing limit 65535 (actual length: {}. Shorten text or reduce books.",
                    bytes.len()
                ),
            ));
        }
        //record the starting address for this book's name
        let name_address = bytes.len() as u16;
        //write the book's name at that address
        let name_bytes = util::encode_string(&book.name).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Error encoding name \"{}\": {:?}", book.name, e),
            )
        })?;
        bytes.extend(name_bytes);
        //end of string
        bytes.push(BYTE_END_OF_STRING);

        if bytes.len() > u16::MAX as usize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "t_book byte buffer exceeds 16-bit addressing limit 65535 (actual length: {}. Shorten text or reduce books.",
                    bytes.len()
                ),
            ));
        }
        //record the starting address for this book's content
        let content_address = bytes.len() as u16;

        //encode each page line by line
        write_pages(&mut bytes, &book).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("in book {}: {:?}", book.id, e),
            )
        })?;
        //end of book
        bytes.push(BYTE_END_OF_STRING);

        //add the address of the book name and book content to the addresses list
        book_addresses.push(name_address);
        book_addresses.push(content_address);

        //increment the progress bar
        bar.inc(1);
    }

    //fill the address space for the book list
    for (i, &address) in book_addresses.iter().enumerate() {
        let start = i * 2;
        bytes[start..start + 2].copy_from_slice(&address.to_le_bytes());
    }

    Ok(bytes)
}

//write all the data from the book to the byte vector
fn write_pages(bytes: &mut Vec<u8>, book: &Book) -> io::Result<()> {
    for (page_idx, page) in book.pages.iter().enumerate() {
        //encode image info at start of page if present
        //image x data
        if let Some(x) = page.image.x {
            bytes.push(BYTE_FORMATTING_CHANGE);
            for x_coordinates in x.to_string().as_bytes() {
                bytes.push(*x_coordinates);
            }
            bytes.push(BYTE_IMAGE_X_POS);
        }
        //image y data
        if let Some(y) = page.image.y {
            bytes.push(BYTE_FORMATTING_CHANGE);
            for y_coordinate in y.to_string().as_bytes() {
                bytes.push(*y_coordinate);
            }
            bytes.push(BYTE_IMAGE_Y_POS);
        }
        //image face data
        if let Some(image_id) = page.image.face_id {
            bytes.push(BYTE_FORMATTING_CHANGE);
            if image_id != 0xFFF {
                for image_id_bytes in image_id.to_string().as_bytes() {
                    bytes.push(*image_id_bytes);
                }
            }
            bytes.push(BYTE_IMAGE);
        }

        //write all the lines of the page to the byte vector, handling formatting
        //appropriately
        write_lines(bytes, &page).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("in page \"{}\": {:?}", page.id, e),
            )
        })?;

        //end of page if not last page of book
        if page_idx + 1 != book.pages.len() {
            bytes.push(BYTE_END_OF_PAGE);
            bytes.push(BYTE_WAIT_FOR_INPUT);
        }
    }

    Ok(())
}

//write the given line's text to the given byte vector, then mark the end of the line if it's not
//the last line of the page
fn write_lines(bytes: &mut Vec<u8>, page: &Page) -> io::Result<()> {
    for (line_idx, line) in page.lines.iter().enumerate() {
        let mut i = 0;
        while i < line.text.len() {
            let remainder = &line.text[i..];
            if let Some(rest) = remainder.strip_prefix(get_json_formatter_prefix(JSON_FORMATTING_COLOR).as_str()) {
                //color change ('<C:number>')
                // push color change byte
                bytes.push(BYTE_COLOR_CHANGE);

                // find number after <C:
                let num_str: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();

                let number = num_str.parse::<u8>().map_err(|e| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("in line {}: Failed to parse string \"{}\" to u8: {}",
                                line.id, num_str, e
                        ),
                    )
                })?;

                bytes.push(number);

                // advance i past the whole <C:n> tag
                i += remainder
                    .chars()
                    .take_while(|c| *c != '>')
                    .map(|c| c.len_utf8())
                    .sum::<usize>()
                    + 1; // +1 for '>'
            } else if remainder.starts_with(get_json_formatter_prefix(JSON_FORMATTING_SIZE_CHANGE).as_str()) {
                //size change ('<S:<single-digit number>>') maps to #<u8>S
                bytes.extend([
                    BYTE_FORMATTING_CHANGE,
                    remainder.as_bytes()[3],
                    JSON_FORMATTING_SIZE_CHANGE as u8
                ]);
                i += 5; // same as before
            } else if remainder.starts_with(get_json_formatter_prefix(JSON_FORMATTING_RUBY).as_str()) {
                //ruby ('<R:number;text>')
                bytes.push(BYTE_FORMATTING_CHANGE);
                let (value, v_length) =
                    util::parse_u16_from_chars(&remainder.chars().collect::<Vec<char>>(), 3)
                        .map_err(|e| {
                            io::Error::new(
                                io::ErrorKind::InvalidInput,
                                format!(
                                    "in line {} \"{}\": Failed to parse string \"{}\" to u16: {}",
                                    line.id, line.text, remainder, e
                                ),
                            )
                        })?;
                bytes.extend(util::encode_string(&value.to_string())?);
                bytes.push(JSON_FORMATTING_RUBY as u8);
                let ruby_text = remainder.split(';').collect::<Vec<_>>()[1]
                    .split('>').collect::<Vec<_>>()[0];
                let ruby_encoded = util::encode_string(ruby_text);
                bytes.extend(ruby_encoded?);
                bytes.push(BYTE_FORMATTING_CHANGE);
                i += ruby_text.len() + v_length + 5;
            } else {
                //normal text
                // push normal character as CP932-encoded byte
                let mut iter = remainder.chars();
                if let Some(normal_char) = iter.next() {
                    let b = util::encode_string(&normal_char.to_string()).map_err(|e| {
                        io::Error::new(
                            io::ErrorKind::InvalidInput,
                            format!(
                                "in line {} \"{}\": Failed to encode char {normal_char} in CP932: {}",
                                line.id, line.text, e
                            ),
                        )
                    })?;
                    bytes.extend(b);
                    i += normal_char.len_utf8();
                }
            }
        }
        // end of line if not last line of page
        if line_idx + 1 != page.lines.len() {
            bytes.push(BYTE_END_OF_LINE);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{books_to_byte_data, get_json_formatter, Book};

    fn book_with_name_length(name_length: usize) -> Book {
        Book {
            id: 0,
            name: "A".repeat(name_length),
            pages: Vec::new(),
        }
    }

    #[test]
    fn offset_accepts_u16_max_and_rejects_overflow() {
        let bytes = books_to_byte_data(vec![book_with_name_length(65530)])
            .expect("Content offset 65535 should fit");

        let content_offset = u16::from_le_bytes([bytes[2], bytes[3]]);
        assert_eq!(content_offset, u16::MAX);

        let err = books_to_byte_data(vec![book_with_name_length(65531)])
            .expect_err("Description offset 65536 should fail");

        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        assert!(err.to_string().contains("65536"), "{err}");
    }

    #[test]
    fn formatting_delimiter_accepts_any_number_of_values() {
        let single_value: &[&str] = &["1"];
        let multiple_values: &[&str] = &["3", "かな"];
        let format_type_1: char = 'R';
        let format_type_2: char = 'S';
        assert_eq!(get_json_formatter(format_type_1, multiple_values), "<R:3;かな>");
        assert_eq!(get_json_formatter(format_type_2, single_value), "<S:1>");

    }
}
