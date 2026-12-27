use indicatif::{ProgressBar, ProgressStyle};
use serde::{Deserialize, Serialize};
use std::fs;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom}; //CP932 compatible

use crate::util;

const DATA_POINTER_ADDRESS_SIZE: usize = 2;

#[derive(Serialize, Deserialize)]
struct Item {
    //FC item table doesn't have item IDs; they are added to increase readability of the resulting json data and for referencing unreadable data by the last known id
    item_id: u16,
    item_name: String,
    item_desc: String,
}

pub fn convert_t_items2_to_json_file(input_path: String) {
    let file_name = util::get_file_name(&input_path)
        .unwrap_or_else(|| panic!("Error getting file name for {input_path}"))
        .to_string();

    let table_data = parse_from_file(&input_path)
        .unwrap_or_else(|e| panic!("Error parsing _dt file {input_path}: {e}"));

    util::write_json_to_file(file_name, &table_data.into_bytes());
}

pub fn convert_json_to_t_items2(input_path: String) {
    let json_data = fs::read_to_string(&input_path)
        .unwrap_or_else(|e| panic!("Error reading json file {input_path}: {e}"));
    let items: Vec<Item> = serde_json::from_str(&json_data)
        .unwrap_or_else(|e| panic!("Error parsing json file {input_path}: {e}"));

    let dt_data = items_to_byte_data(items)
        .map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("Error converting parsed json to byte data for {input_path}:\n{e}"),
            )
        }).unwrap();

    util::write_dt_to_file("t_item2".to_string(), &dt_data);
}

fn parse_from_file(path: &str) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut address_bytes = [0u8; 2];

    //get the address of the first datum (the beginning of the file is a collection of addresses
    //that refer to each datum)
    file.read_exact(&mut address_bytes)?;
    let address_first_datum = u16::from_le_bytes(address_bytes);

    //set up the progress bar
    let style = ProgressStyle::default_bar()
        .template("[{bar:40.cyan/blue}] {prefix} {pos}/{len}")
        .unwrap()
        .progress_chars("█🮆🮅🮄▀🮃🮂▔ ");
    let bar = ProgressBar::new((address_first_datum as u64 - 2) / 2).with_style(style);

    let mut index_current_datum: u16 = 0;

    let mut items = Vec::new();

    let mut id = 0;

    //until the address of the first datum is reached, keep reading datums from pointers at the
    //beginning of the file
    while index_current_datum != address_first_datum {
        //read the address of the current datum from the pointer list
        file.seek(SeekFrom::Start(index_current_datum as u64))?;
        file.read_exact(&mut address_bytes)?;
        let address_current_datum: u16 = u16::from_le_bytes(address_bytes);

        //move to the address previously read and parse the name and description from the datum
        file.seek(SeekFrom::Start(address_current_datum as u64 + (DATA_POINTER_ADDRESS_SIZE as u64 * 2)))?;

        let datum_name = util::parse_string_until_null_byte(&mut file)?;
        let datum_desc = util::parse_string_until_null_byte(&mut file)?;

        //add the item data to the item list
        items.push(Item {
            item_id: id,
            item_name: datum_name,
            item_desc: datum_desc,
        });

        //increment things as necessary
        index_current_datum += 2;
        bar.inc(1);
        id += 1;
    }

    //serialize the finalized item list as json data
    let json = serde_json::to_string_pretty(&items)?;

    Ok(json)
}

fn items_to_byte_data(items: Vec<Item>) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut item_addresses = Vec::new();

    let item_count = items.len();
    let item_header_length = 2 * item_count;

    //reserve the item address space
    bytes.resize(item_header_length, 0);

    //set up the progress bar
    let style = ProgressStyle::default_bar()
        .template("[{bar:40.cyan/blue}] {prefix} {pos}/{len}")
        .unwrap()
        .progress_chars("█🮆🮅🮄▀🮃🮂▔ ");
    let bar = ProgressBar::new(item_count as u64).with_style(style);

    for item in items {
        if bytes.len() > u16::MAX as usize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("t_item2 byte buffer exceeds 16-bit addressing limit 65535 (actual length: {}. Shorten text or reduce items.", bytes.len())
            ));
        }

        //record the starting address for this item's data
        let address = bytes.len() as u16;
        item_addresses.push(address);

        //reserve the name and desc address space for this item
        let item_data_address_pos = bytes.len();
        bytes.resize(item_data_address_pos + (DATA_POINTER_ADDRESS_SIZE * 2), 0);

        //encode the name and description in CP932
        let name_bytes = util::encode_string(&item.item_name)
            .map_err(|e| {
                io::Error::new(
                    e.kind(),
                    format!("Error encoding item name \"{}\" for id {}: {e}", item.item_name, item.item_id))
            })?;
        let desc_bytes = util::encode_string(&item.item_desc)
            .map_err(|e| {
                io::Error::new(
                    e.kind(),
                    format!("Error encoding item description \"{}\" for id {}: {e}", item.item_desc, item.item_id))
            })?;

        //write the name to the buffer followed by a null byte
        let name_address = util::write_bytes_to_buffer(&mut bytes, name_bytes)
            .map_err(|e| {
                io::Error::new(
                    e.kind(),
                    format!("Writing t_item2 item {} name: {e}", item.item_id)
                )
            })?;

        //write the description to the buffer right after the name, again followed by a null byte
        let desc_address = util::write_bytes_to_buffer(&mut bytes, desc_bytes)
            .map_err(|e| {
                io::Error::new(
                    e.kind(),
                    format!("Writing t_item2 item {} description: {e}", item.item_id)
                )
            })?;

        //fill the address space for this item
        bytes[item_data_address_pos..item_data_address_pos + 2]
            .copy_from_slice(&name_address.to_le_bytes());
        bytes[item_data_address_pos + 2..item_data_address_pos + 4]
            .copy_from_slice(&desc_address.to_le_bytes());

        //increment the progress bar
        bar.inc(1);
    }

    //fill the address space for the item list
    for (i, &address) in item_addresses.iter().enumerate() {
        let start = i * 2;
        bytes[start..start + 2].copy_from_slice(&address.to_le_bytes());
    }

    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::{Item, items_to_byte_data};

    #[test]
    fn variable_length_data_pointers_track_encoded_positions() {
        for (name, expected_desc_offset) in [("Potion", 13u16), ("Hi-Potion", 16u16)] {
            let bytes = items_to_byte_data(vec![Item {
                item_id: 0,
                item_name: name.to_owned(),
                item_desc: "Restores HP".to_owned(),
            }]).unwrap_or_else(|e| panic!("{}", e));

            let record_offset = u16::from_le_bytes([bytes[0], bytes[1]]);
            let name_offset = u16::from_le_bytes([bytes[2], bytes[3]]);
            let desc_offset = u16::from_le_bytes([bytes[4], bytes[5]]);

            assert_eq!(record_offset, 2);
            assert_eq!(name_offset, 6, "name pointer for {name}");
            assert_eq!(desc_offset, expected_desc_offset, "description pointer for {name}");

            assert_eq!(
                &bytes[usize::from(name_offset)..usize::from(desc_offset)],
                format!("{name}\0").as_bytes()
            );

            assert_eq!(&bytes[usize::from(desc_offset)..], b"Restores HP\0");
        }
    }

    fn item_with_name_length(name_length: usize) -> Item {
        Item {
            item_id: 0,
            item_name: "A".repeat(name_length),
            item_desc: "Restores HP".to_owned(),
        }
    }

    #[test]
    fn offset_accepts_u16_max_and_rejects_overflow() {
        let bytes = items_to_byte_data(vec![item_with_name_length(65528)])
            .expect("Description offset 65535 should fit");

        let desc_offset = u16::from_le_bytes([bytes[4], bytes[5]]);
        assert_eq!(desc_offset, u16::MAX);
        assert_eq!(&bytes[usize::from(desc_offset)..], b"Restores HP\0");

        let err = items_to_byte_data(vec![item_with_name_length(65529)])
            .expect_err("Description offset 65536 should fail");

        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        assert!(err.to_string().contains("65536"), "{err}");
    }
}
