use indicatif::{ProgressBar, ProgressStyle};
use serde::{Deserialize, Serialize};
use std::fs;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom}; //CP932 compatible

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

const JSON_FORMATTING_TAG_OPEN: char = '<';
const JSON_FORMATTING_TAG_SEPARATOR: char = ':';
const FORMATTING_SIZE_CHANGE: char = 'S';
const FORMATTING_RUBY: char = 'R';
const FORMATTING_COLOR_CHANGE: char = 'C';
const JSON_FORMATTING_TAG_CLOSE: char = '>';

#[derive(Serialize, Deserialize)]
struct Image {
    x: Option<u16>,
    y: Option<u16>,
    face_id: Option<u16>,
    reset: bool,
}

impl Default for Image {
    fn default() -> Self {
        Self {
            x: None,
            y: None,
            face_id: None,
            reset: false,
        }
    }
}

impl Image {
    fn update_x(&mut self, x: Option<u16>) -> &mut Self {
        if !self.reset {
            self.x = x.or(self.x);
        }
        self
    }

    fn update_y(&mut self, y: Option<u16>) -> &mut Self {
        if !self.reset {
            self.y = y.or(self.y);
        }
        self
    }

    fn update_face(&mut self, face_id: Option<u16>) -> &mut Self {
        if let Some(id) = face_id {
            self.face_id = Some(id);
            self.reset = false;
        }
        self
    }

    fn update_reset(&mut self, reset: bool) -> &mut Self {
        if reset {
            *self = Self {
                reset: true,
                ..Self::default()
            };
        }
        self
    }

    fn update(&mut self, overrides: Image) -> &mut Self {
        self
            .update_face(overrides.face_id)
            .update_x(overrides.x)
            .update_y(overrides.y)
            .update_reset(overrides.reset)
    }

    fn is_default(&self) -> bool {
        self.x.is_none() && self.y.is_none() && self.face_id.is_none() && !self.reset
    }

    fn field_to_bytes(value: Option<u16>, formatting_byte: u8) -> Vec<u8> {
        let mut bytes = Vec::new();
        if let Some(value) = value {
            bytes.push(BYTE_FORMATTING_CHANGE);
            bytes.extend_from_slice(value.to_string().as_bytes());
            bytes.push(formatting_byte);
        };

        bytes
    }

    fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        if self.reset {
            bytes.push(BYTE_FORMATTING_CHANGE);
            bytes.push(BYTE_IMAGE);
            return bytes
        };

        bytes.extend(Image::field_to_bytes(self.x, BYTE_IMAGE_X_POS));
        bytes.extend(Image::field_to_bytes(self.y, BYTE_IMAGE_Y_POS));
        bytes.extend(Image::field_to_bytes(self.face_id, BYTE_IMAGE));

        bytes
    }
}

#[derive(Serialize, Deserialize)]
struct Line {
    id: u8,
    text: String,
}

impl Line {
    fn get_tag_length(remainder: &str) -> io::Result<usize> {
        let end = remainder.find('>').ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Formatting tag is missing a closing '>'"
            )
        })?;
        Ok(end + 1) // +1 for '>'
    }

    fn format_color_tag_to_bytes(remainder: &str) -> io::Result<(Vec<u8>, usize)> {
        let rest = remainder.strip_prefix(get_json_formatter_prefix(FORMATTING_COLOR_CHANGE).as_str())
            .expect("remainder.starts_with must be checked before passing it to format_color_tag_to_bytes");

        let mut bytes = Vec::new();

        // push color change byte
        bytes.push(BYTE_COLOR_CHANGE);

        // find number after <C:
        let num_str: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();

        let number: u8 = num_str.parse::<u16>().map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Failed to parse string \"{num_str}\" to u16: {e}")
            )
        })? as u8;

        bytes.push(number);

        // advance past the whole <C:n> tag
        let incrementor = Self::get_tag_length(remainder)?;

        Ok((bytes, incrementor))
    }

    fn format_size_tag_to_bytes(remainder: &str) -> io::Result<(Vec<u8>, usize)> {
        let incrementor = Self::get_tag_length(remainder)?;

        let value_str = &remainder["<S:".len()..(incrementor - 1)];
        let value = match value_str.as_bytes() {
            [digit] if digit.is_ascii_digit() => *digit,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("Expected one ASCII digit, instead received {value_str:?}")
                ))
            }
        };

        Ok((
            vec![BYTE_FORMATTING_CHANGE, value, FORMATTING_SIZE_CHANGE as u8],
            incrementor
        ))
    }

    fn format_ruby_tag_to_bytes(remainder: &str) -> io::Result<(Vec<u8>, usize)> {
        let incrementor = Self::get_tag_length(remainder)?;

        let tag_value = &remainder["<R:".len()..(incrementor - 1)];
        let (number, ruby_text) = tag_value.split_once(';').ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Ruby formatting tag is missing a ';'"
            )
        })?;

        let ruby_encoded = util::encode_string(ruby_text);

        let ruby_size = number.parse::<u8>().map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Failed to parse string \"{number}\" to u8:\n\t{e}")
            )
        })?;

        let mut bytes = Vec::new();

        bytes.push(BYTE_FORMATTING_CHANGE);
        bytes.extend(util::encode_string(&ruby_size.to_string())?);
        bytes.push(FORMATTING_RUBY as u8);
        bytes.extend(ruby_encoded?);
        bytes.push(BYTE_FORMATTING_CHANGE);

        let incrementor = Self::get_tag_length(remainder)?;

        Ok((bytes, incrementor))
    }

    fn normal_char_to_bytes(remainder: &str) -> io::Result<(Vec<u8>, usize)> {
        // push normal character as CP932-encoded byte
        let mut iter = remainder.chars();
        let Some(normal_char) = iter.next() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Attempted to read after the end of the string.",
            ))
        };

        let encoded_char = util::encode_string(&normal_char.to_string()).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Failed to encode char {normal_char} in CP932:\n\t{e}"),
            )
        })?;

        let mut bytes = Vec::new();
        bytes.extend(encoded_char);

        let incrementor = normal_char.len_utf8();

        Ok((bytes, incrementor))
    }

    fn to_bytes(&self, is_last_line: bool) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut i = 0;
        while i < self.text.len() {
            let (result_bytes, incrementor) = match &self.text[i..] {
                //color change ('<C:number>') maps to [0x07, number as u8]
                remainder if remainder.starts_with(get_json_formatter_prefix(FORMATTING_COLOR_CHANGE).as_str()) => {
                    Self::format_color_tag_to_bytes(remainder).map_err(|e| {
                        io::Error::new(
                            e.kind(),
                            format!("Failed to format color tag at char {i} to bytes:\n\t{e}"),
                        )
                    })
                }
                //size change ('<S:<single-digit number>>') maps to #<u8>S
                remainder if remainder.starts_with(get_json_formatter_prefix(FORMATTING_SIZE_CHANGE).as_str()) => {
                    Self::format_size_tag_to_bytes(remainder).map_err(|e| {
                        io::Error::new(
                            e.kind(),
                            format!("Failed to format size tag at char {i} to bytes:\n\t{e}"),
                        )
                    })
                }
                //ruby ('<R:number;text>') maps to #
                remainder if remainder.starts_with(get_json_formatter_prefix(FORMATTING_RUBY).as_str()) => {
                    Self::format_ruby_tag_to_bytes(remainder).map_err(|e| {
                        io::Error::new(
                            e.kind(),
                            format!("Failed to format ruby tag at char {i} to bytes:\n\t{e}"),
                        )
                    })
                }
                remainder => {
                    Self::normal_char_to_bytes(remainder)
                }
            }?;

            bytes.extend(result_bytes);
            i += incrementor;
        }

        // end of line if not last line of page
        if !is_last_line {
            bytes.push(BYTE_END_OF_LINE);
        }

        Ok(bytes)
    }
}

#[derive(Serialize, Deserialize)]
struct Page {
    id: u8,
    image: Option<Image>,
    lines: Vec<Line>,
}

impl Page {
    fn update_image(&mut self, image: Image) -> &mut Page {
        if !image.is_default() {
            self.image.get_or_insert_default()
                .update(image);
        }
        self
    }

    //encode image info at start of page if present
    fn image_to_bytes(&self) -> Vec<u8> {
        let Some(image) = &self.image else {
            return Vec::new();
        };
        image.to_bytes()
    }

    fn lines_to_bytes(&self) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();

        for (line_idx, line) in self.lines.iter().enumerate() {
            let is_last_line = line_idx + 1 == self.lines.len();

            bytes.extend(line.to_bytes(is_last_line).map_err(|e| {
                io::Error::new(
                    e.kind(),
                    format!("In line {line_idx} of page {}: {e}", self.id),
                )
            })?);
        }

        Ok(bytes)
    }

    fn to_bytes(&self) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();

        bytes.extend(self.image_to_bytes());
        bytes.extend(self.lines_to_bytes().map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("In page {}: {e}", self.id)
            )
        })?);

        Ok(bytes)
    }
}

#[derive(Serialize, Deserialize)]
struct Book {
    id: u16,
    name: String,
    pages: Vec<Page>,
}

impl Book {
    fn to_bytes(&self) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();

        for (page_idx, page) in self.pages.iter().enumerate() {
            bytes.extend(page.to_bytes()?);

            //end of page if not last page of book
            if page_idx + 1 != self.pages.len() {
                bytes.extend([
                    BYTE_END_OF_PAGE,
                    BYTE_WAIT_FOR_INPUT
                ]);
            }
        }


        bytes.push(BYTE_END_OF_STRING);

        Ok(bytes)
    }
}

//-----START Helper functions-----
fn get_json_formatter_prefix(formatting_char: char) -> String {
    format!("{}{}{}",
            JSON_FORMATTING_TAG_OPEN,
            formatting_char,
            JSON_FORMATTING_TAG_SEPARATOR
    )
}

fn get_json_formatter(formatting_char: char, values: &[&str]) -> String {
    format!("{}{}{}",
            get_json_formatter_prefix(formatting_char),
            values.join(";"),
            JSON_FORMATTING_TAG_CLOSE)
}
//-----END Helper functions-----

//NOTE: code for converting from _dt to json-------------------------------------------------------

//enum for the status of the current book
enum ReadStatus {
    Continue,
    EndPage,
    EndBook,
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
    (ruby_string, length)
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
        page.update_image(Image { x: None, y: None, face_id: None, reset: true });
        return Ok(1);
    }

    let (value, value_length) = util::parse_u16_from_chars(line_chars_unformatted, start_index).unwrap();

    match line_chars_unformatted[start_index as usize + value_length] {
        //F, image/face id
        '\u{0046}' => {
            page.update_image(Image { x: None, y: None, face_id: Some(value), reset: false });
            Ok(value_length + 1)
        }
        //S, text size
        '\u{0053}' => {
            line.text.push_str(&get_json_formatter(
                FORMATTING_SIZE_CHANGE,
                &[value.to_string().as_str()]
            ));
            Ok(2)
        }
        //R, ruby, only used in JP
        '\u{0052}' => {
            util::parse_u16_from_chars(line_chars_unformatted, start_index).unwrap();
            let (ruby_text, ruby_length) =
                read_substring_until_hash(line_chars_unformatted, start_index + value_length as u16 + 1);
            line.text.push_str(&get_json_formatter(
                FORMATTING_RUBY,
                &[value.to_string().as_str(), ruby_text.as_str()]
            ));
            Ok(value_length + ruby_length + 1)
        }
        //x position of face/image
        '\u{0078}' => {
            page.update_image(Image {x: Some(value), y: None, face_id: None, reset: false });
            Ok(value_length + 1)
        }
        //y position of face/image
        '\u{0079}' => {
            page.update_image(Image { x: None, y: Some(value), face_id: None, reset: false });
            Ok(value_length + 1)
        }
        _ => panic!(
            "Expected a known formatting type in string but received '#...{}' with line starting at {:02X} {:02X}",
            line_chars_unformatted[start_index as usize + value_length + 1],
            address_bytes[0],
            address_bytes[1]
        ),
    }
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
                    FORMATTING_COLOR_CHANGE,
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

/// Read all the lines for one page out and add them to a page.
///
/// Return a result of a tuple with the page and a bool determining whether the book is done.
fn read_page(file: &mut File, page_id: u8) -> io::Result<(Page, bool)> {
    let mut page = Page {
        id: page_id,
        image: None,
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
fn parse_from_file(path: &str, progress_bar_style: Option<ProgressStyle>) -> io::Result<String> {
    let mut file  = File::open(path)?;
    let mut pointer_bytes = [0u8; 2];
    file.read_exact(&mut pointer_bytes)?;
    let header_length = u16::from_le_bytes(pointer_bytes);

    if header_length < 4 || header_length % 4 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid book header length {header_length}: expected a positive multiple of 4"),
        ));
    }

    let file_len = file.metadata()?.len();
    if u64::from(header_length) >= file_len {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("first book data offset {header_length} is outside the {file_len}-byte file"),
        ));
    }

    //set up the progress bar
    let bar = if let Some(progress_bar_style) = progress_bar_style {
        Some(ProgressBar::new(header_length as u64 / 4).with_style(progress_bar_style))
    } else {
        None
    };

    let mut books: Vec<Book> = Vec::new();
    let mut index: u16 = 0;
    let mut book_id: u16 = 0;

    while index != header_length {
        //seek to the current book's name pointer
        file.seek(SeekFrom::Start(index as u64))?;
        //read the name address value from the pointer
        file.read_exact(&mut pointer_bytes)?;
        let name_addr = u16::from_le_bytes(pointer_bytes);
        //read the content address value from the next pointer
        file.read_exact(&mut pointer_bytes)?;
        let content_addr = u16::from_le_bytes(pointer_bytes);

        let data_range = u64::from(header_length)..file_len;

        for addr in [name_addr, content_addr] {
            if !data_range.contains(&u64::from(addr)) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "book {book_id} offset {addr} is outside the data range {header_length}..{file_len}"
                    ),
                ));
            }
        }

        //seek to the name
        file.seek(SeekFrom::Start(name_addr as u64))?;
        let title = util::parse_string_until_null_byte(&mut file)?;
        //seek to the content
        file.seek(SeekFrom::Start(content_addr as u64))?;
        let book = read_book(&mut file, book_id, title)?;
        books.push(book);

        index += 4;
        book_id += 1;

        if let Some(bar) = &bar {
            bar.inc(1);
        }
    }

    serde_json::to_string_pretty(&books).map_err(|e| io::Error::new(
        io::ErrorKind::InvalidData,
        format!("failed to serialize books:\n\t{e}"),
    ))
}

pub fn convert_t_book_to_json_file(input_path: String) {
    let file_name = util::get_file_name(&input_path)
        .unwrap_or_else(|| panic!("Error getting file name for {input_path}"))
        .to_string();

    let progress_bar_style = ProgressStyle::default_bar()
        .template("[{bar:40.cyan/blue}] {prefix} {pos}/{len}")
        .unwrap()
        .progress_chars("█🮆🮅🮄▀🮃🮂▔ ");

    let table_data = parse_from_file(&input_path, Some(progress_bar_style))
        .unwrap_or_else(|e| panic!("Error parsing json file ({input_path}):\n\t{e}"));

    util::write_json_to_file(file_name, &table_data.into_bytes());
}

//NOTE: code for converting from json to _dt-------------------------------------------------------
fn validate_book_offset(offset: usize) -> io::Result<u16> {
    u16::try_from(offset).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("t_book byte buffer exceeds 16-bit addressing limit {} (actual length: {}). Shorten text or reduce books, or create a new book data table.",
                    u16::MAX,
                    offset
            ),
        )})
}

fn books_to_byte_data(books: Vec<Book>, progress_bar_style: Option<ProgressStyle>) -> io::Result<Vec<u8>> {
    let mut bytes: Vec<u8> = Vec::new();

    let book_count = books.len();
    let book_header_length = 4 * book_count;

    //reserve the address space
    bytes.resize(book_header_length, 0x00);

    //set up the progress bar
    let bar = if let Some(progress_bar_style) = progress_bar_style {
        Some(ProgressBar::new(book_count as u64).with_style(progress_bar_style))
    } else {
        None
    };

    for (index, book) in books.into_iter().enumerate() {
        let name_offset = validate_book_offset(bytes.len()).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("in book {} ({}):\n\t{})", book.id, book.name, e)
            )
        })?;
        //write the book's name at that address
        let name_bytes = util::encode_string(&book.name).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("in book {} ({}):\n\t{}", book.id, book.name, e)
            )
        })?;

        bytes.extend(name_bytes);
        bytes.push(BYTE_END_OF_STRING);

        let content_offset = validate_book_offset(bytes.len()).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("in book {} ({}):\n\t{})", book.id, book.name, e)
            )
        })?;
        let content = book.to_bytes().map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("in book {} ({}):\n\t{}", book.id, book.name, e),
            )
        })?;

        bytes.extend(content);

        let header_address = index * 4;
        bytes[header_address..(header_address + 2)].copy_from_slice(&name_offset.to_le_bytes());
        bytes[(header_address + 2)..(header_address + 4)].copy_from_slice(&content_offset.to_le_bytes());

        //increment the progress bar
        if let Some(bar) = &bar {
            bar.inc(1);
        }
    }

    Ok(bytes)
}

pub fn convert_json_to_t_book(input_path: String) {
    let json_data = fs::read_to_string(&input_path)
        .unwrap_or_else(|e| panic!("Error reading json file {input_path}:\n\t{e}"));
    let books: Vec<Book> = serde_json::from_str(&json_data)
        .unwrap_or_else(|e| panic!("Error parsing json file {input_path}:\n\t{e}"));

    let progress_bar_style = ProgressStyle::default_bar()
        .template("[{bar:40.cyan/blue}] {prefix} {pos}/{len}")
        .unwrap()
        .progress_chars("█🮆🮅🮄▀🮃🮂▔ ");

    let data_table = books_to_byte_data(books, Some(progress_bar_style))
        .unwrap_or_else(|e| panic!("Error converting parsed json to byte data for {input_path}:\n\t{e}"));

    let file_name = util::get_file_name(&input_path)
        .unwrap_or_else(|| panic!("Error parsing file name for {input_path}"))
        .to_string();

    util::write_dt_to_file(file_name, &data_table);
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
        let bytes = books_to_byte_data(vec![book_with_name_length(65530)], None)
            .expect("Content offset 65535 should fit");

        let name_offset = u16::from_le_bytes([bytes[0], bytes[1]]);
        assert_eq!(name_offset, 4, "the book name starts after the four-byte header");

        let content_offset = u16::from_le_bytes([bytes[2], bytes[3]]);
        assert_eq!(content_offset, u16::MAX);

        let err = books_to_byte_data(vec![book_with_name_length(65531)], None)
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
