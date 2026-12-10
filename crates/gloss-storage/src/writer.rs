//! Single-Writer Actor thread with debounced coalescing for high-frequency node drags.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{bounded, Receiver, RecvTimeoutError, Sender};
use gloss_core::{DomainEvent, MindMapNodeId};

use crate::error::StorageError;
use crate::repository::StorageEngine;

/// Default debounce window in milliseconds for coalescing mind-map drag updates.
pub const DEFAULT_DEBOUNCE_MS: u64 = 300;

const WRITER_CHANNEL_CAPACITY: usize = 1024;

enum WriterMsg {
    Events(Vec<DomainEvent>),
    Flush(Sender<Result<(), StorageError>>),
    Shutdown(Sender<Result<(), StorageError>>),
}

/// Handle to the background Single-Writer Actor serializing SQLite transactions.
pub struct StorageWriterHandle {
    sender: Option<Sender<WriterMsg>>,
    join_handle: Option<JoinHandle<()>>,
    committed_txs: Arc<AtomicU64>,
}

impl StorageWriterHandle {
    /// Spawns a dedicated Single-Writer Actor owning `engine` with the specified `debounce_ms` window.
    #[must_use]
    pub fn spawn(engine: StorageEngine, debounce_ms: u64) -> Self {
        let (sender, receiver) = bounded(WRITER_CHANNEL_CAPACITY);
        let committed_txs = Arc::new(AtomicU64::new(0));
        let actor_tx_counter = Arc::clone(&committed_txs);

        let join_handle = thread::Builder::new()
            .name("gloss-storage-writer".to_string())
            .spawn(move || {
                run_writer_actor(engine, receiver, debounce_ms, &actor_tx_counter);
            })
            .expect("failed to spawn gloss-storage-writer thread");

        Self {
            sender: Some(sender),
            join_handle: Some(join_handle),
            committed_txs,
        }
    }

    /// Enqueues domain events for asynchronous persistence by the Single-Writer Actor.
    pub fn enqueue_events(&self, events: Vec<DomainEvent>) -> Result<(), StorageError> {
        let sender = self.sender.as_ref().ok_or(StorageError::ChannelClosed)?;
        if events.is_empty() {
            return Ok(());
        }
        sender
            .send(WriterMsg::Events(events))
            .map_err(|_| StorageError::ChannelClosed)
    }

    /// Blocks until all previously enqueued structural events and debounced moves are committed.
    pub fn flush(&self) -> Result<(), StorageError> {
        let sender = self.sender.as_ref().ok_or(StorageError::ChannelClosed)?;
        let (reply_tx, reply_rx) = bounded(1);
        sender
            .send(WriterMsg::Flush(reply_tx))
            .map_err(|_| StorageError::ChannelClosed)?;
        reply_rx.recv().map_err(|_| StorageError::ChannelClosed)?
    }

    /// Returns the total number of SQLite transactions committed by this writer actor.
    #[must_use]
    pub fn committed_tx_count(&self) -> u64 {
        self.committed_txs.load(Ordering::SeqCst)
    }

    /// Flushes any pending debounced moves, stops the background actor, and joins its thread.
    pub fn shutdown(mut self) -> Result<(), StorageError> {
        self.shutdown_inner()
    }

    fn shutdown_inner(&mut self) -> Result<(), StorageError> {
        let flush_res = if let Some(sender) = self.sender.take() {
            let (reply_tx, reply_rx) = bounded(1);
            match sender.send(WriterMsg::Shutdown(reply_tx)) {
                Ok(()) => reply_rx.recv().map_err(|_| StorageError::ChannelClosed)?,
                Err(_) => Err(StorageError::ChannelClosed),
            }
        } else {
            Ok(())
        };

        if let Some(handle) = self.join_handle.take() {
            if handle.join().is_err() {
                return Err(StorageError::WriterFailed(
                    "storage writer actor thread panicked".to_string(),
                ));
            }
        }

        flush_res
    }
}

impl Drop for StorageWriterHandle {
    fn drop(&mut self) {
        let _ = self.shutdown_inner();
    }
}

fn run_writer_actor(
    mut engine: StorageEngine,
    receiver: Receiver<WriterMsg>,
    debounce_ms: u64,
    committed_txs: &AtomicU64,
) {
    let debounce_duration = Duration::from_millis(debounce_ms);
    let mut pending_moves: HashMap<MindMapNodeId, (f32, f32)> = HashMap::new();
    let mut deadline: Option<Instant> = None;
    let mut pending_async_error: Option<String> = None;

    loop {
        let msg = match deadline {
            Some(dl) => match receiver.recv_deadline(dl) {
                Ok(msg) => msg,
                Err(RecvTimeoutError::Timeout) => {
                    deadline = None;
                    if let Err(err) =
                        flush_pending_moves(&mut engine, &mut pending_moves, committed_txs)
                    {
                        record_async_error(&mut pending_async_error, &err);
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    let _ = flush_pending_moves(&mut engine, &mut pending_moves, committed_txs);
                    break;
                }
            },
            None => match receiver.recv() {
                Ok(msg) => msg,
                Err(_) => {
                    let _ = flush_pending_moves(&mut engine, &mut pending_moves, committed_txs);
                    break;
                }
            },
        };

        match msg {
            WriterMsg::Events(events) => {
                if events.is_empty() {
                    continue;
                }
                let all_debounced_moves = events.iter().all(|ev| {
                    matches!(
                        ev,
                        DomainEvent::MindMapNodeMoved {
                            debounced: true,
                            ..
                        }
                    )
                });

                if all_debounced_moves {
                    for ev in events {
                        if let DomainEvent::MindMapNodeMoved { node_id, x, y, .. } = ev {
                            pending_moves.insert(node_id, (x, y));
                        }
                    }
                    if debounce_duration.is_zero() {
                        deadline = None;
                        if let Err(err) =
                            flush_pending_moves(&mut engine, &mut pending_moves, committed_txs)
                        {
                            record_async_error(&mut pending_async_error, &err);
                        }
                    } else {
                        deadline = Some(Instant::now() + debounce_duration);
                    }
                } else {
                    deadline = None;
                    let mut batch = drain_moves_sorted(&mut pending_moves);
                    batch.extend(events);
                    match engine.apply_events_batch(&batch) {
                        Ok(true) => {
                            committed_txs.fetch_add(1, Ordering::SeqCst);
                        }
                        Ok(false) => {}
                        Err(err) => {
                            record_async_error(&mut pending_async_error, &err);
                        }
                    }
                }
            }
            WriterMsg::Flush(reply_tx) => {
                deadline = None;
                let res = flush_with_prior_error(
                    &mut engine,
                    &mut pending_moves,
                    &mut pending_async_error,
                    committed_txs,
                );
                let _ = reply_tx.send(res);
            }
            WriterMsg::Shutdown(reply_tx) => {
                let res = flush_with_prior_error(
                    &mut engine,
                    &mut pending_moves,
                    &mut pending_async_error,
                    committed_txs,
                );
                let _ = reply_tx.send(res);
                break;
            }
        }
    }
}

fn record_async_error(slot: &mut Option<String>, err: &StorageError) {
    if slot.is_none() {
        *slot = Some(err.to_string());
    }
}

fn drain_moves_sorted(pending_moves: &mut HashMap<MindMapNodeId, (f32, f32)>) -> Vec<DomainEvent> {
    if pending_moves.is_empty() {
        return Vec::new();
    }
    let mut entries: Vec<(MindMapNodeId, (f32, f32))> = pending_moves.drain().collect();
    entries.sort_by_key(|(id, _)| *id);
    entries
        .into_iter()
        .map(|(node_id, (x, y))| DomainEvent::MindMapNodeMoved {
            node_id,
            x,
            y,
            debounced: false,
        })
        .collect()
}

fn flush_pending_moves(
    engine: &mut StorageEngine,
    pending_moves: &mut HashMap<MindMapNodeId, (f32, f32)>,
    committed_txs: &AtomicU64,
) -> Result<(), StorageError> {
    if pending_moves.is_empty() {
        return Ok(());
    }
    let events = drain_moves_sorted(pending_moves);
    if engine.apply_events_batch(&events)? {
        committed_txs.fetch_add(1, Ordering::SeqCst);
    }
    Ok(())
}

fn flush_with_prior_error(
    engine: &mut StorageEngine,
    pending_moves: &mut HashMap<MindMapNodeId, (f32, f32)>,
    pending_async_error: &mut Option<String>,
    committed_txs: &AtomicU64,
) -> Result<(), StorageError> {
    flush_pending_moves(engine, pending_moves, committed_txs)?;
    if let Some(err_msg) = pending_async_error.take() {
        return Err(StorageError::WriterFailed(err_msg));
    }
    Ok(())
}
