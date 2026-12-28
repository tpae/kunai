//! Checking the tree that a new version names.

use super::*;

// ------------------------------------------------------------ the tree walk

/// A block new to the pin, to hold at publish.
pub struct NewBlock {
    pub cid: Cid,
    pub size: u64,
    pub links: Vec<Cid>,
}

/// What checking tree versions found, for [`hold_tree`].
pub struct Walk {
    pub new: Vec<NewBlock>,
    /// Stats worked out by this walk, saved at commit.
    pub stats: Vec<(Cid, Stats)>,
}

pub(super) struct Seen {
    pub(super) new: bool,
    pub(super) size: Option<u64>,
}

pub(super) struct Walker<'a> {
    pub(super) s: &'a AppState,
    pub(super) pin: String,
    pub(super) seen: HashMap<Cid, Seen>,
    /// The links of the tree blocks read, by CID.
    pub(super) trees: HashMap<Cid, Vec<Cid>>,
    /// Stats worked out here.
    pub(super) memo: HashMap<Cid, Stats>,
    /// The most links one version may have, and those read of this one.
    pub(super) most: Option<u64>,
    pub(super) plan: String,
    pub(super) links: u64,
    /// Blocks visited.
    pub(super) done: HashSet<Cid>,
    pub(super) new: Vec<NewBlock>,
    /// Blocks read ahead of their turn, taken by [`Walker::read`].
    pub(super) ahead: HashMap<Cid, Vec<u8>>,
}

/// Blocks looked up and read together by the walk, and the bytes of them
/// held at once. Reads are concurrent; checks stay in order.
pub(super) const AHEAD_BLOCKS: usize = 512;
pub(super) const AHEAD_BYTES: u64 = 32 << 20;
/// Block-store reads in flight for one publish.
pub(super) const READS: usize = 32;

pub(super) fn not_uploaded(cid: &Cid) -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "missing_block",
        format!("block {cid} is not staged for this pin and not part of an earlier version; stage it and publish again"),
    )
}

impl Walker<'_> {
    /// The pin may use the block: it holds it or staged it.
    pub(super) fn admit(&mut self, cid: &Cid) -> ApiResult<&Seen> {
        if let std::collections::hash_map::Entry::Vacant(at) = self.seen.entry(*cid) {
            let k = cid.to_string();
            let c = self.s.db.read();
            let seen = match db::held_size(&c, &self.pin, &k)? {
                Some(size) => Seen { new: false, size },
                None => match db::staged_size(&c, &self.pin, &k)? {
                    Some(size) => Seen { new: true, size: Some(size) },
                    None => return Err(not_uploaded(cid)),
                },
            };
            at.insert(seen);
        }
        self.seen.get(cid).ok_or_else(|| not_uploaded(cid))
    }

    pub(super) fn known(&self, cid: &Cid) -> ApiResult<bool> {
        Ok(self.memo.contains_key(cid) || db::stats(&self.s.db.read(), &cid.to_string())?.is_some())
    }

    /// Look up the next queued blocks in one go and read, concurrently, the
    /// ones the walk will open. Only a head start: what is missing or
    /// refused is left for the walk to find in its turn. Returns how many
    /// queued blocks it covered.
    pub(super) async fn read_ahead(&mut self, queue: &VecDeque<Cid>, done: &HashSet<Cid>) -> ApiResult<usize> {
        self.ahead.clear();
        let mut want = vec![];
        let mut covered = 0;
        {
            let c = self.s.db.read();
            let mut bytes = 0u64;
            for cid in queue.iter().take(AHEAD_BLOCKS) {
                if bytes >= AHEAD_BYTES {
                    break;
                }
                let k = cid.to_string();
                if !self.seen.contains_key(cid) {
                    let seen = match db::held_size(&c, &self.pin, &k)? {
                        Some(size) => Seen { new: false, size },
                        None => match db::staged_size(&c, &self.pin, &k)? {
                            Some(size) => Seen { new: true, size: Some(size) },
                            None => break,
                        },
                    };
                    self.seen.insert(*cid, seen);
                }
                covered += 1;
                let Some(seen) = self.seen.get(cid) else { break };
                if done.contains(cid) {
                    continue;
                }
                if cid.codec() == cids::RAW {
                    continue; // counted by its size, not read
                }
                if seen.new || !(self.memo.contains_key(cid) || db::stats(&c, &k)?.is_some()) {
                    bytes += seen.size.unwrap_or(MAX_BLOCK as u64);
                    want.push(*cid);
                }
            }
        }
        want.sort();
        want.dedup();
        // What a push brought lies together, in the order the walk needs it.
        let store = &self.s.store;
        let got: Vec<(Cid, Option<Bytes>)> = futures::stream::iter(want)
            .map(|cid| async move { anyhow::Ok((cid, store.get_block_near(&cid.to_string()).await?)) })
            .buffer_unordered(READS)
            .try_collect()
            .await?;
        self.ahead.extend(got.into_iter().filter_map(|(c, b)| Some((c, b?.to_vec()))));
        Ok(covered)
    }

    pub(super) async fn read(&mut self, cid: &Cid) -> ApiResult<Vec<u8>> {
        if let Some(b) = self.ahead.remove(cid) {
            return Ok(b);
        }
        match self.s.store.get_block_near(&cid.to_string()).await? {
            Some(b) => Ok(b.to_vec()),
            None => Err(ApiError::new(StatusCode::BAD_REQUEST, "missing_block", format!("block {cid} is no longer stored; stage it and publish again"))),
        }
    }

    /// A file or symlink block, by its sealed size.
    pub(super) fn blob(sealed: u64) -> Stats {
        let n = sealed.saturating_sub(SEAL_OVERHEAD as u64);
        Stats { kind: "blob".into(), files: 1, bytes: n, largest: n }
    }

    /// Visit every block the pin does not already hold with known stats,
    /// reading what must be read. Blocks held and checked are not opened.
    pub(super) async fn collect(&mut self, root: &Cid) -> ApiResult<()> {
        let mut queue: VecDeque<Cid> = VecDeque::from([*root]);
        let mut done = std::mem::take(&mut self.done);
        let mut until_ahead = 0usize;
        self.links = 0;
        while !queue.is_empty() {
            if until_ahead == 0 {
                until_ahead = self.read_ahead(&queue, &done).await?.max(1);
            }
            until_ahead -= 1;
            let Some(cid) = queue.pop_front() else {
                break;
            };
            let is_new = self.admit(&cid)?.new;
            if done.contains(&cid) {
                continue;
            }
            let known = self.known(&cid)?;
            done.insert(cid);
            // A file block is counted by its size alone. A tree block held
            // and checked is not opened again.
            if cid.codec() == cids::RAW {
                let size = match self.seen.get(&cid).and_then(|s| s.size) {
                    Some(z) => z,
                    None => self.read(&cid).await?.len() as u64,
                };
                if size < SEAL_OVERHEAD as u64 {
                    return Err(ApiError::bad(format!("block {cid} is too short to be sealed")));
                }
                if !known {
                    self.memo.insert(cid, Self::blob(size));
                }
                if is_new {
                    self.new.push(NewBlock { cid, size, links: vec![] });
                }
                continue;
            }
            if known && !is_new {
                continue;
            }
            let bytes = self.read(&cid).await?;
            if let Ok(list) = decode_block::<PieceList>(&bytes) {
                self.piece_list(&cid, &list, &mut done).await?;
                if is_new {
                    self.new.push(NewBlock { cid, size: bytes.len() as u64, links: list.pieces });
                }
                continue;
            }
            if let Ok(list) = decode_block::<ChunkList>(&bytes) {
                self.chunk_list(&cid, &list, &mut done).await?;
                if is_new {
                    self.new.push(NewBlock { cid, size: bytes.len() as u64, links: list.chunks });
                }
                continue;
            }
            let block = tree::tree_block(&cid, &bytes).map_err(|e| ApiError::bad(format!("block {cid} is neither a tree block nor a list of pieces: {e}")))?;
            self.count(block.links.len())?;
            queue.extend(block.links.iter().copied());
            if is_new {
                self.new.push(NewBlock { cid, size: bytes.len() as u64, links: block.links.clone() });
            }
            self.trees.insert(cid, block.links);
        }
        self.done = done;
        Ok(())
    }

    /// Links read, against the most a version of the plan can need: a few
    /// blocks can name others millions of times, and each is a step here and
    /// in the index.
    pub(super) fn count(&mut self, links: usize) -> ApiResult<()> {
        self.links += links as u64;
        match self.most {
            Some(max) if self.links > max => Err(over(
                "links_per_version",
                &self.plan,
                format!("this version has over {max} links between its blocks, more than the {} plan has room for", self.plan),
                max,
                self.links,
            )),
            _ => Ok(()),
        }
    }

    /// Check the lists of a large file as far as can be done without its key:
    /// pieces that could be sealed ones, under lists of the one shape their
    /// number allows (`tree::chunk_span`). How long the file is, and how it was
    /// cut, is sealed; it is counted by what it takes. No piece is read.
    pub(super) async fn piece_list(&mut self, top: &Cid, list: &PieceList, done: &mut HashSet<Cid>) -> ApiResult<()> {
        let bad = |cid: &Cid, what: &str| ApiError::bad(format!("piece list {cid}: {what}"));
        // One piece is a plain file and has no list.
        if list.pieces.len() < 2 {
            return Err(bad(top, "a file of one piece has no list"));
        }
        self.count(list.pieces.len())?;
        if list.pieces.iter().all(|c| c.codec() == cids::RAW) {
            let st = self.pieces_under(top, list, done).await?;
            self.memo.insert(*top, st);
            return Ok(());
        }
        let mut all = Stats { kind: "chunks".into(), files: 1, bytes: 0, largest: 0 };
        for (i, c) in list.pieces.iter().enumerate() {
            if c.codec() != cids::DAG_CBOR {
                return Err(bad(top, "it links pieces and lists"));
            }
            let new = self.admit(c)?.new;
            let bytes = self.read(c).await?;
            let sub = decode_block::<PieceList>(&bytes).map_err(|_| bad(top, &format!("{c} is not a piece list")))?;
            if sub.pieces.iter().any(|p| p.codec() != cids::RAW) {
                return Err(bad(c, "more than two lists inside each other"));
            }
            if i + 1 < list.pieces.len() && sub.pieces.len() != FANOUT {
                return Err(bad(c, "only the last list of a file may have room"));
            }
            self.count(sub.pieces.len())?;
            let st = self.pieces_under(c, &sub, done).await?;
            all.bytes = all.bytes.saturating_add(st.bytes);
            self.memo.insert(*c, st);
            if new && done.insert(*c) {
                self.new.push(NewBlock { cid: *c, size: bytes.len() as u64, links: sub.pieces });
            }
        }
        all.largest = all.bytes;
        self.memo.insert(*top, all);
        Ok(())
    }

    /// The pieces one list links, and what they add up to.
    pub(super) async fn pieces_under(&mut self, cid: &Cid, list: &PieceList, done: &mut HashSet<Cid>) -> ApiResult<Stats> {
        if list.pieces.is_empty() || list.pieces.len() > FANOUT {
            return Err(ApiError::bad(format!("piece list {cid}: it has 1 to {FANOUT} pieces")));
        }
        let mut bytes = 0u64;
        for p in &list.pieces {
            let (new, size) = {
                let seen = self.admit(p)?;
                (seen.new, seen.size)
            };
            let size = match size {
                Some(z) => z,
                None => self.read(p).await?.len() as u64,
            };
            if size <= SEAL_OVERHEAD as u64 {
                return Err(ApiError::bad(format!("piece list {cid}: {p} is too short to be a sealed piece")));
            }
            bytes = bytes.saturating_add(size - SEAL_OVERHEAD as u64);
            if new && done.insert(*p) {
                self.new.push(NewBlock { cid: *p, size, links: vec![] });
            }
        }
        Ok(Stats { kind: "chunks".into(), files: 1, bytes, largest: bytes })
    }

    /// Check the lists of a large file of before layout 4: the one shape its size allows
    /// (`tree::chunk_span`), and full sealed chunks but the last, which add
    /// up to the size it names. No chunk is read for this.
    pub(super) async fn chunk_list(&mut self, cid: &Cid, list: &ChunkList, done: &mut HashSet<Cid>) -> ApiResult<()> {
        // One chunk is a plain file and has no list.
        if list.size <= tree::CHUNK as u64 {
            return Err(ApiError::bad(format!("chunk list {cid}: a file of {} bytes has no chunk list", list.size)));
        }
        self.count(list.chunks.len())?;
        self.chunks_under(cid, list, done).await?;
        self.memo.insert(*cid, Stats { kind: "chunks".into(), files: 1, bytes: list.size, largest: list.size });
        Ok(())
    }

    /// One list and the lists under it, down to the chunks.
    pub(super) async fn chunks_under(&mut self, cid: &Cid, list: &ChunkList, done: &mut HashSet<Cid>) -> ApiResult<()> {
        let bad = |what: &str| ApiError::bad(format!("chunk list {cid}: {what}"));
        let leaves = usize::try_from(list.size.div_ceil(tree::CHUNK as u64)).map_err(|_| bad("its size is too large"))?;
        let span = tree::chunk_span(leaves, FANOUT);
        let (count, codec) = match span {
            None => (leaves, cids::RAW),
            Some(s) => (leaves.div_ceil(s), cids::DAG_CBOR),
        };
        if leaves == 0 || list.chunks.len() != count || list.chunks.iter().any(|c| c.codec() != codec) {
            return Err(bad(&format!(
                "a file of {} bytes has {count} links in this list, all to {}",
                list.size,
                if span.is_none() { "file chunks" } else { "chunk lists" }
            )));
        }
        if let Some(span) = span {
            let under = span as u64 * tree::CHUNK as u64;
            for (i, c) in list.chunks.iter().enumerate() {
                let want = under.min(list.size - i as u64 * under);
                let new = self.admit(c)?.new;
                // Held and checked before: only its size matters.
                if !new && let Some(st) = db::stats(&self.s.db.read(), &c.to_string())?.filter(|st| st.kind == "chunks") {
                    if st.bytes != want {
                        return Err(bad(&format!("{c} holds {} bytes where {want} belong", st.bytes)));
                    }
                    continue;
                }
                // Read even if the pin has it: what it says is part of this
                // file's size.
                let bytes = self.read(c).await?;
                let sub = decode_block::<ChunkList>(&bytes).map_err(|_| bad(&format!("{c} is not a chunk list")))?;
                if sub.size != want {
                    return Err(bad(&format!("{c} holds {} bytes where {want} belong", sub.size)));
                }
                if done.contains(c) {
                    continue;
                }
                Box::pin(self.chunks_under(c, &sub, done)).await?;
                self.memo.insert(*c, Stats { kind: "chunks".into(), files: 1, bytes: sub.size, largest: sub.size });
                done.insert(*c);
                if new {
                    self.new.push(NewBlock { cid: *c, size: bytes.len() as u64, links: sub.chunks });
                }
            }
            return Ok(());
        }
        let seal = SEAL_OVERHEAD as u64;
        for (i, leaf) in list.chunks.iter().enumerate() {
            let want = (list.size - i as u64 * tree::CHUNK as u64).min(tree::CHUNK as u64) + seal;
            let (new, size) = {
                let seen = self.admit(leaf)?;
                (seen.new, seen.size)
            };
            let size = match size {
                Some(z) => z,
                None => self.read(leaf).await?.len() as u64,
            };
            if size != want {
                return Err(bad(&format!("chunk {i} is a block of {size} bytes where one of {want} belongs")));
            }
            if new && done.insert(*leaf) {
                self.new.push(NewBlock { cid: *leaf, size, links: vec![] });
            }
        }
        Ok(())
    }

    /// The stats of a block, from this walk or from the index.
    pub(super) fn stat(&mut self, cid: &Cid) -> ApiResult<Stats> {
        if let Some(st) = self.memo.get(cid) {
            return Ok(st.clone());
        }
        if let Some(st) = db::stats(&self.s.db.read(), &cid.to_string())? {
            return Ok(st);
        }
        // From the blocks at the bottom up, without recursion: how deep it
        // goes is up to who made it. Each entry is a block and how many of its
        // links are added up.
        let mut stack = vec![(*cid, 0usize, Stats { kind: "tree".into(), files: 0, bytes: 0, largest: 0 })];
        while let Some((at, i, st)) = stack.last_mut() {
            let links = self.trees.get(at).ok_or_else(|| ApiError::internal(format!("tree walk: no stats for {at}")))?;
            let Some(l) = links.get(*i) else {
                self.memo.insert(*at, st.clone());
                stack.pop();
                continue;
            };
            let below = match self.memo.get(l) {
                Some(b) => Some(b.clone()),
                None if self.trees.contains_key(l) => None,
                None => Some(db::stats(&self.s.db.read(), &l.to_string())?.ok_or_else(|| ApiError::internal(format!("tree walk: no stats for {l}")))?),
            };
            match below {
                None => stack.push((*l, 0, Stats { kind: "tree".into(), files: 0, bytes: 0, largest: 0 })),
                Some(b) => {
                    // A block named twice counts twice, so this can pass any
                    // number; the most the index holds is over every limit.
                    let add = |a: u64, b: u64| a.saturating_add(b).min(i64::MAX as u64);
                    st.files = add(st.files, b.files);
                    st.bytes = add(st.bytes, b.bytes);
                    st.largest = st.largest.max(b.largest);
                    *i += 1;
                }
            }
        }
        self.memo.get(cid).cloned().ok_or_else(|| not_uploaded(cid))
    }
}

/// Check the tree versions of a publish from their roots: every block is
/// held by the pin or staged by it, and every new block is well formed. The
/// entries are sealed, so names, git IDs and the commit are the readers' to
/// check. A block several versions share is checked once. Returns each
/// root's stats.
pub async fn check_trees(s: &AppState, pin: &str, roots: &[Cid]) -> ApiResult<(Vec<Stats>, Walk)> {
    let plan = plan_of(s, pin)?;
    let mut w = Walker {
        s,
        pin: pin.to_string(),
        seen: HashMap::new(),
        trees: HashMap::new(),
        memo: HashMap::new(),
        most: max_staged_blocks(&plan.plan),
        plan: plan.name,
        links: 0,
        done: HashSet::new(),
        new: vec![],
        ahead: HashMap::new(),
    };
    let mut out = vec![];
    for root in roots {
        if root.codec() != cids::DAG_CBOR {
            return Err(ApiError::bad("a version's tree must be a dag-cbor tree block"));
        }
        w.collect(root).await?;
        let st = w.stat(root)?;
        if st.kind != "tree" {
            return Err(ApiError::bad("a version's tree must be a tree block"));
        }
        out.push(st);
    }
    let stats = w.memo.into_iter().collect();
    Ok((out, Walk { new: w.new, stats }))
}

/// Hold a checked tree in the index (inside the publish transaction):
/// rows for its new blocks, a count on every link of a new block, one
/// count on the root for each version that has it, the staged rows used, and the stats
/// worked out. Touches only new blocks and their links.
pub fn hold_tree(tx: &rusqlite::Transaction, pin: &str, roots: &[Cid], walk: &Walk) -> rusqlite::Result<()> {
    for b in &walk.new {
        db::hold(tx, pin, &b.cid.to_string(), Some(b.size), true, 0)?;
    }
    for b in &walk.new {
        for l in &b.links {
            db::hold(tx, pin, &l.to_string(), None, true, 1)?;
        }
        tx.prepare_cached("DELETE FROM staged WHERE pin = ?1 AND cid = ?2")?.execute(params![pin, b.cid.to_string()])?;
    }
    for root in roots {
        db::hold(tx, pin, &root.to_string(), None, true, 1)?;
    }
    for (cid, st) in &walk.stats {
        db::put_stats(tx, &cid.to_string(), st)?;
    }
    Ok(())
}
