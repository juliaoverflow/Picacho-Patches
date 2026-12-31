//! Files of a few kilobytes that would recurse without end or read as
//! gigabytes, and the limits that end them.

use outlook_pst::{
    limits,
    ltp::prop_context::PropertyValue,
    messaging::{
        folder::Folder,
        named_prop::NamedPropertyGuid,
        store::{Store, UnicodeStore},
    },
    UnicodePstFile,
};
use std::{io, rc::Rc};

/// Writes PST files (Unicode, not encoded) that read as whole.
struct Pst {
    at: u64,
    out: Vec<(u64, Vec<u8>)>,
    blocks: Vec<(u64, u64, u16)>,
    nodes: Vec<(u32, u64, u64)>,
    n: u64,
}

fn crc(data: &[u8]) -> u32 {
    data.iter().fold(0, |mut crc, byte| {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & 0_u32.wrapping_sub(crc & 1));
        }
        crc
    })
}

fn signature(at: u64, block: u64) -> u16 {
    let v = (at ^ block) as u32;
    ((v >> 16) ^ v) as u16
}

fn le(values: &[u64], size: usize) -> Vec<u8> {
    values
        .iter()
        .flat_map(|v| v.to_le_bytes()[..size].to_vec())
        .collect()
}

impl Pst {
    fn new() -> Self {
        Self {
            at: 0x4800,
            out: Vec::new(),
            blocks: Vec::new(),
            nodes: Vec::new(),
            n: 4,
        }
    }

    fn block_id(&mut self, internal: bool) -> u64 {
        self.n += 1;
        self.n << 2 | if internal { 2 } else { 0 }
    }

    fn put(&mut self, id: u64, data: &[u8]) -> u64 {
        let size = (data.len() + 16 + 63) / 64 * 64;
        let mut raw = data.to_vec();
        raw.resize(size - 16, 0);
        raw.extend(le(&[data.len() as u64], 2));
        raw.extend(le(&[u64::from(signature(self.at, id))], 2));
        raw.extend(le(&[u64::from(crc(data))], 4));
        raw.extend(le(&[id], 8));
        self.out.push((self.at, raw));
        self.blocks.push((id, self.at, data.len() as u16));
        self.at += size as u64;
        id
    }

    fn data(&mut self, data: &[u8]) -> u64 {
        let id = self.block_id(false);
        self.put(id, data)
    }

    /// An XBLOCK (level 1) or XXBLOCK (level 2), as block `id`.
    fn tree_as(&mut self, id: u64, level: u8, blocks: &[u64]) -> u64 {
        let mut data = vec![1, level];
        data.extend(le(&[blocks.len() as u64], 2));
        data.extend([0; 4]);
        data.extend(le(blocks, 8));
        self.put(id, &data)
    }

    fn tree(&mut self, level: u8, blocks: &[u64]) -> u64 {
        let id = self.block_id(true);
        self.tree_as(id, level, blocks)
    }

    /// An SLBLOCK of (node, data, sub-nodes), or an SIBLOCK of (node,
    /// block) at level 1, as block `id`.
    fn sub_nodes_as(&mut self, id: u64, level: u8, count: usize, entries: &[u64]) -> u64 {
        let mut data = vec![2, level];
        data.extend(le(&[count as u64], 2));
        data.extend([0; 4]);
        data.extend(le(entries, 8));
        self.put(id, &data)
    }

    fn sub_nodes(&mut self, entries: &[(u32, u64)]) -> u64 {
        let id = self.block_id(true);
        let flat: Vec<u64> = entries
            .iter()
            .flat_map(|(node, data)| [u64::from(*node), *data, 0])
            .collect();
        self.sub_nodes_as(id, 0, entries.len(), &flat)
    }

    fn node(&mut self, node: u32, data: u64, sub: u64) {
        self.nodes.push((node, data, sub));
    }

    /// A B-tree page at `level`; `cycle`: its one entry leads to itself.
    fn page(&mut self, kind: u8, entries: &[Vec<u8>], size: usize, level: u8) -> (u64, u64) {
        let at = (self.at + 511) / 512 * 512;
        let id = self.n + 100;
        self.n += 1;
        self.at = at + 512;
        let mut body: Vec<u8> = entries.concat();
        if level > 0 {
            body = le(&[0, id, at], 8);
        }
        body.resize(488, 0);
        let count = if level > 0 { 1 } else { entries.len() };
        let size = if level > 0 { 24 } else { size };
        body.extend([count as u8, (488 / size) as u8, size as u8, level, 0, 0, 0, 0]);
        let mut page = body.clone();
        page.extend([kind, kind]);
        page.extend(le(&[u64::from(signature(at, id))], 2));
        page.extend(le(&[u64::from(crc(&body))], 4));
        page.extend(le(&[id], 8));
        self.out.push((at, page));
        (id, at)
    }

    /// The file; `looped`: the node B-tree's page leads to itself.
    fn write(mut self, looped: bool) -> Vec<u8> {
        self.nodes.sort_unstable();
        self.blocks.sort_unstable();
        let nodes: Vec<_> = self
            .nodes
            .iter()
            .map(|(node, data, sub)| le(&[u64::from(*node), *data, *sub, 0], 8))
            .collect();
        let blocks: Vec<_> = self
            .blocks
            .iter()
            .map(|(id, at, size)| {
                let mut e = le(&[*id, *at], 8);
                e.extend(le(&[u64::from(*size), 2], 2));
                e.extend([0; 4]);
                e
            })
            .collect();
        let n = self.page(0x81, &nodes, 32, u8::from(looped));
        let b = self.page(0x80, &blocks, 24, 0);

        let mut root = le(&[0], 4);
        root.extend(le(&[self.at, 0x4400, 0, 0], 8));
        root.extend(le(&[n.0, n.1, b.0, b.1], 8));
        root.extend([2, 0, 0, 0]);
        let mut header = le(&[0x4D53, 23, 19], 2);
        header.extend([1, 1]);
        header.extend(le(&[0, 0], 4));
        header.extend(le(&[0, 1000], 8));
        header.extend(le(&[1], 4));
        header.extend(le(&[0x400; 32], 4));
        header.extend([0; 8]);
        header.extend(root);
        header.extend([0; 4]);
        header.extend([0xFF; 256]);
        header.extend([0x80, 0, 0, 0]);
        header.extend(le(&[0x4000], 8));
        header.resize(516, 0);

        let mut file = vec![0; self.at as usize];
        let mut head = b"!BDN".to_vec();
        head.extend(le(&[u64::from(crc(&header[..471]))], 4));
        head.extend(&header);
        head.extend(le(&[u64::from(crc(&header))], 4));
        file[..head.len()].copy_from_slice(&head);
        for (at, data) in &self.out {
            file[*at as usize..][..data.len()].copy_from_slice(data);
        }
        file
    }
}

fn heap(kind: u8, allocs: &[Vec<u8>], root: u32) -> Vec<u8> {
    let mut body = Vec::new();
    let mut offsets = vec![12];
    for a in allocs {
        body.extend(a);
        offsets.push(12 + body.len() as u64);
    }
    if body.len() % 2 != 0 {
        body.push(0);
    }
    let mut out = le(&[12 + body.len() as u64], 2);
    out.extend([0xEC, kind]);
    out.extend(le(&[u64::from(root), 0], 4));
    out.extend(body);
    out.extend(le(&[allocs.len() as u64, 0], 2));
    out.extend(le(&offsets, 2));
    out
}

const fn hid(i: usize) -> u32 {
    (i as u32) << 5
}

enum Value {
    /// Kept on the heap.
    Heap(Vec<u8>),
    /// The number itself: a small value, or a sub-node.
    Number(u32),
}

/// A property context of (id, type, value).
fn properties(mut props: Vec<(u16, u16, Value)>) -> Vec<u8> {
    props.sort_by_key(|p| p.0);
    let mut allocs = vec![Vec::new(), Vec::new()];
    let mut records = Vec::new();
    for (id, kind, value) in props {
        let value = match value {
            Value::Heap(bytes) => {
                allocs.push(bytes);
                hid(allocs.len())
            }
            Value::Number(n) => n,
        };
        records.extend(le(&[u64::from(id), u64::from(kind)], 2));
        records.extend(le(&[u64::from(value)], 4));
    }
    let mut header = vec![0xB5, 2, 6, 0];
    header.extend(le(&[u64::from(hid(2))], 4));
    allocs[0] = header;
    allocs[1] = records;
    heap(0xBC, &allocs, hid(1))
}

const KEY: [u8; 16] = [b'K'; 16];
const TOP: u32 = 0x8022;

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn store_properties(extra: Vec<(u16, u16, Value)>) -> Vec<(u16, u16, Value)> {
    let mut entry = vec![0; 4];
    entry.extend(KEY);
    entry.extend(le(&[u64::from(TOP)], 4));
    let mut props = vec![
        (0x0FF9, 0x102, Value::Heap(KEY.to_vec())),
        (0x3001, 0x1F, Value::Heap(utf16("Mail"))),
        (0x35E0, 0x102, Value::Heap(entry)),
    ];
    props.extend(extra);
    props
}

fn store(p: &mut Pst, extra: Vec<(u16, u16, Value)>, sub: u64) {
    let data = p.data(&properties(store_properties(extra)));
    p.node(0x21, data, sub);
}

/// The top folder, with `rows` rows in its hierarchy table.
fn folder(p: &mut Pst, rows: usize) {
    let data = p.data(&properties(vec![
        (0x3001, 0x1F, Value::Heap(utf16("Inbox"))),
        (0x3602, 3, Value::Number(1)),
    ]));
    p.node(TOP, data, 0);
    let row = |i: usize| {
        let mut row = le(&[u64::from(TOP), i as u64], 4);
        row.push(0xC0);
        row
    };
    let block = |p: &mut Pst, n: usize| p.data(&(0..n).flat_map(row).collect::<Vec<u8>>());
    let mut blocks = Vec::new();
    if rows >= 908 {
        let full = block(p, 908);
        blocks = vec![full; rows / 908];
    }
    if rows % 908 != 0 {
        let last = block(p, rows % 908);
        blocks.push(last);
    }
    let data = if blocks.len() == 1 {
        blocks[0]
    } else {
        p.tree(1, &blocks)
    };
    let rows_node = 0x1F + hid(5);
    // Columns: row id and row version.
    let mut info = vec![0x7C, 2];
    info.extend(le(&[8, 8, 8, 9], 2));
    info.extend(le(&[u64::from(hid(2)), u64::from(rows_node), 0], 4));
    for (tag, offset, bit) in [(0x67F2_0003_u32, 0_u16, 0_u8), (0x67F3_0003, 4, 1)] {
        info.extend(tag.to_le_bytes());
        info.extend(offset.to_le_bytes());
        info.extend([4, bit]);
    }
    let mut index = vec![0xB5, 4, 4, 0];
    index.extend([0; 4]);
    let table = p.data(&heap(0x7C, &[info, index], hid(1)));
    let sub = p.sub_nodes(&[(rows_node, data)]);
    p.node(0x802D, table, sub);
}

/// Limits small enough for the files here, the same in every test.
fn small_limits() {
    limits::set_max_tree_bytes(1 << 20);
    limits::set_max_object_bytes(2 << 20);
    limits::set_max_table_rows(10_000);
}

fn open(name: &str, file: Vec<u8>) -> io::Result<Rc<UnicodeStore>> {
    small_limits();
    let path = std::env::temp_dir().join(format!("outlook-pst-{}-{name}.pst", std::process::id()));
    std::fs::write(&path, file)?;
    let store = UnicodePstFile::open(&path).and_then(|f| UnicodeStore::read(Rc::new(f)));
    let _ = std::fs::remove_file(&path);
    store
}

#[track_caller]
fn refused(name: &str, file: Vec<u8>, why: &str) {
    assert!(file.len() < 64 * 1024, "{} bytes", file.len());
    let error = open(name, file).err().map(|e| format!("{e:?}"));
    assert!(
        error.as_deref().is_some_and(|e| e.contains(why)),
        "{error:?}"
    );
}

fn top(store: &Rc<UnicodeStore>) -> io::Result<Rc<dyn Folder>> {
    let entry = store.properties().ipm_sub_tree_entry_id()?;
    store.open_folder(&entry)
}

fn rows_of(folder: &Rc<dyn Folder>) -> Option<usize> {
    folder.hierarchy_table().map(|t| t.rows_matrix().count())
}

#[test]
fn large_honest_files_are_read() {
    let mut p = Pst::new();
    // 24 blocks of 8 KiB on a node of their own: 196 KB.
    let leaf = p.data(&[b'A'; 8176]);
    let tree = p.tree(1, &[leaf; 24]);
    let node = 0x1F + hid(6);
    let sub = p.sub_nodes(&[(node, tree)]);
    store(&mut p, vec![(0x3003, 0x102, Value::Number(node))], sub);
    folder(&mut p, 5_000);
    let store = open("honest", p.write(false)).unwrap();
    assert!(matches!(
        store.properties().get(0x3003),
        Some(PropertyValue::Binary(b)) if b.buffer().len() == 24 * 8176
    ));
    assert_eq!(rows_of(&top(&store).unwrap()), Some(5_000));
}

#[test]
fn a_block_that_lists_itself() {
    let mut p = Pst::new();
    let x = p.block_id(true);
    p.tree_as(x, 1, &[x]);
    p.node(0x21, x, 0);
    folder(&mut p, 1);
    refused("loop", p.write(false), "InvalidInternalBlockLevel");
}

#[test]
fn a_block_named_again_and_again() {
    let mut p = Pst::new();
    let leaf = p.data(&[b'A'; 8176]);
    let x = p.tree(1, &[leaf; 1021]);
    let xx = p.tree(2, &[x; 16]);
    let node = 0x1F + hid(6);
    let sub = p.sub_nodes(&[(node, xx)]);
    store(&mut p, vec![(0x3003, 0x102, Value::Number(node))], sub);
    folder(&mut p, 1);
    refused("shared", p.write(false), "A data tree past its limit");
}

#[test]
fn one_value_named_by_many_properties() {
    let mut p = Pst::new();
    let leaf = p.data(&[b'A'; 8176]);
    let tree = p.tree(1, &[leaf; 4]);
    let node = 0x1F + hid(6);
    let sub = p.sub_nodes(&[(node, tree)]);
    let props = (0..100_u16)
        .map(|i| (0x6000 + i, 0x102, Value::Number(node)))
        .collect();
    store(&mut p, props, sub);
    folder(&mut p, 1);
    refused("many", p.write(false), "An object's values past its limit");
}

#[test]
fn a_list_said_to_have_billions_of_texts() {
    let mut p = Pst::new();
    store(&mut p, vec![(0x3003, 0x101F, Value::Heap(vec![0xFF; 4]))], 0);
    folder(&mut p, 1);
    refused("count", p.write(false), "A list's members past its limit");
}

#[test]
fn a_list_of_empty_texts_counts_against_the_object() {
    let mut p = Pst::new();
    // 100,000 texts, each the offset of the list's end: 400 KB of offsets,
    // and far more once each is a `Vec` of its own.
    let count = 100_000_u32;
    let end = (4 * (count + 1)).to_le_bytes();
    let mut first = count.to_le_bytes().to_vec();
    first.extend(end.repeat(2_043));
    let first = p.data(&first);
    let full = p.data(&end.repeat(2_044));
    let rest = (count as usize + 1) - 2_044;
    let last = p.data(&end.repeat(rest % 2_044));
    let mut blocks = vec![first];
    blocks.extend(vec![full; rest / 2_044]);
    blocks.push(last);
    let tree = p.tree(1, &blocks);
    let node = 0x1F + hid(6);
    let sub = p.sub_nodes(&[(node, tree)]);
    store(&mut p, vec![(0x3003, 0x101F, Value::Number(node))], sub);
    folder(&mut p, 1);
    refused("texts", p.write(false), "An object's values past its limit");
}

#[test]
fn heap_tree_entries_that_name_their_own_page() {
    let mut p = Pst::new();
    // 22 levels of an index page whose two entries are itself.
    let mut header = vec![0xB5, 2, 6, 22];
    header.extend(le(&[u64::from(hid(2))], 4));
    let mut entries = Vec::new();
    for key in [1_u16, 2] {
        entries.extend(key.to_le_bytes());
        entries.extend(hid(2).to_le_bytes());
    }
    let data = p.data(&heap(0xBC, &[header, entries], hid(1)));
    p.node(0x21, data, 0);
    refused("heap", p.write(false), "A heap tree's pages past its limit");
}

#[test]
fn a_b_tree_page_that_leads_to_itself() {
    let mut p = Pst::new();
    store(&mut p, Vec::new(), 0);
    folder(&mut p, 1);
    refused("page", p.write(true), "InvalidBTreePageLevel");
}

#[test]
fn a_sub_node_block_that_leads_to_itself() {
    let mut p = Pst::new();
    let node = 0x1F + hid(6);
    let x = p.block_id(true);
    p.sub_nodes_as(x, 1, 1, &[u64::from(node), x]);
    store(&mut p, vec![(0x3003, 0x102, Value::Number(node))], x);
    folder(&mut p, 1);
    refused("sub", p.write(false), "InvalidInternalBlockLevel");
}

#[test]
fn a_list_of_guids_has_no_count_in_front() {
    // Read with one, the first four bytes of a GUID say how many follow.
    let mut p = Pst::new();
    store(&mut p, vec![(0x3003, 0x1048, Value::Heap(vec![0xFF; 32]))], 0);
    folder(&mut p, 1);
    let store = open("guids", p.write(false)).unwrap();
    assert!(matches!(
        store.properties().get(0x3003),
        Some(PropertyValue::MultipleGuid(guids)) if guids.len() == 2
    ));
}

#[test]
fn a_stale_free_count_and_a_message_without_sub_nodes() {
    let mut p = Pst::new();
    // The store's heap says one allocation was freed; none was.
    let mut data = properties(store_properties(Vec::new()));
    let map = usize::from(u16::from_le_bytes([data[0], data[1]]));
    data[map + 2] = 1;
    let data = p.data(&data);
    p.node(0x21, data, 0);
    let message = p.data(&properties(vec![(
        0x0037,
        0x1F,
        Value::Heap(utf16("Alone")),
    )]));
    p.node(0x0020_0024, message, 0);
    let store = open("stale", p.write(false)).unwrap();
    let entry = store.properties().make_entry_id(0x0020_0024.into()).unwrap();
    let message = store.open_message(&entry, None).unwrap();
    assert!(message.attachment_table().is_none() && message.recipient_table().is_none());
}

#[test]
fn a_table_of_too_many_rows() {
    let mut p = Pst::new();
    store(&mut p, Vec::new(), 0);
    folder(&mut p, 20_000);
    let store = open("rows", p.write(false)).unwrap();
    assert_eq!(rows_of(&top(&store).unwrap()), None);
}

#[test]
fn a_heap_allocation_that_ends_past_its_block() {
    let mut p = Pst::new();
    let mut data = properties(store_properties(Vec::new()));
    let end = data.len();
    data[end - 2..].copy_from_slice(&0xFFF0_u16.to_le_bytes());
    let data = p.data(&data);
    p.node(0x21, data, 0);
    refused("heap-end", p.write(false), "InvalidHeapPageAllocOffset");
}

/// A store with one property on the sub-nodes of `block`.
fn store_on(p: &mut Pst, block: u64) {
    let node = 0x1F + hid(6);
    store(p, vec![(0x3003, 0x102, Value::Number(node))], block);
    folder(p, 1);
}

#[test]
fn a_block_shorter_than_its_header() {
    let mut p = Pst::new();
    let id = p.block_id(true);
    p.put(id, &[2, 0, 0, 0]);
    store_on(&mut p, id);
    refused("short", p.write(false), "InvalidBlockSize(4)");
}

#[test]
fn a_block_of_more_entries_than_it_holds() {
    // 0x4000 entries of eight bytes, or 0x8000, are 0 in sixteen bits.
    for (level, count) in [(0, 0xFFFF), (1, 0x1000), (1, 0xFFFF)] {
        let mut p = Pst::new();
        let id = p.block_id(true);
        p.sub_nodes_as(id, level, count, &[0; 6]);
        store_on(&mut p, id);
        refused("entries", p.write(false), "InvalidInternalBlockEntryCount");
    }
}

#[test]
fn a_block_said_to_be_larger_than_any() {
    for size in [8177, 0xFFF0, 0xFFFF] {
        let mut p = Pst::new();
        store(&mut p, Vec::new(), 0);
        folder(&mut p, 1);
        p.blocks[0].2 = size;
        refused("size", p.write(false), "InvalidBlockSize");
    }
}

#[test]
fn a_table_whose_rows_take_no_bytes() {
    let mut p = Pst::new();
    store(&mut p, Vec::new(), 0);
    folder(&mut p, 1);
    p.nodes.retain(|n| n.0 != 0x802D);
    let rows = p.data(&[0; 64]);
    let rows_node = 0x1F + hid(5);
    let mut info = vec![0x7C, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    info.extend(le(&[u64::from(hid(2)), u64::from(rows_node), 0], 4));
    let mut index = vec![0xB5, 4, 4, 0];
    index.extend([0; 4]);
    let table = p.data(&heap(0x7C, &[info, index], hid(1)));
    let sub = p.sub_nodes(&[(rows_node, rows)]);
    p.node(0x802D, table, sub);
    let store = open("no-row", p.write(false)).unwrap();
    assert_eq!(rows_of(&top(&store).unwrap()), None);
}

#[test]
fn named_properties_past_the_end_of_their_streams() {
    let mut p = Pst::new();
    store(&mut p, Vec::new(), 0);
    folder(&mut p, 1);
    let map = p.data(&properties(vec![
        (0x0001, 3, Value::Number(251)),
        (0x0002, 0x102, Value::Heap(vec![7; 16])),
        (0x0003, 0x102, Value::Heap(vec![0; 8])),
        (0x0004, 0x102, Value::Heap(vec![0; 8])),
    ]));
    p.node(0x61, map, 0);
    let store = open("named", p.write(false)).unwrap();
    let map = store.named_property_map().unwrap();
    let map = map.properties();
    assert_eq!(map.stream_guid().unwrap().len(), 1);
    assert!(map.lookup_guid(NamedPropertyGuid::GuidIndex(9)).is_err());
    assert!(map.lookup_string(4).is_ok());
    assert!(map.lookup_string(9).is_err());
    assert!(map.lookup_string(u32::MAX).is_err());
}
