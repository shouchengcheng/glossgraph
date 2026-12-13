package com.glossgraph.android.data

import com.glossgraph.android.core.NormRect
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.io.OutputStream
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.Future
import java.util.concurrent.atomic.AtomicLong

/**
 * Pending coalesced region screenshot persistence request for a single card.
 */
data class RegionPersistRequest(
    val cardId: String,
    val anchorId: String,
    val normRect: NormRect,
    val rev: Long,
    val previousNormRect: NormRect,
    val previousBlobHash: String,
    val encodePng: (OutputStream) -> Unit,
    val persistDbTransaction: (newBlobHash: String) -> Unit,
    val onCommitted: (newBlobHash: String, rev: Long) -> Unit = { _, _ -> },
    val onFailureRollback: (previousNormRect: NormRect, previousBlobHash: String, error: Throwable) -> Unit = { _, _, _ -> }
)

data class StartupCleanupReport(
    val deletedTempFiles: List<String>,
    val deletedOrphanImages: List<String>
)

/**
 * Single-threaded serial asset store enforcing:
 * 1. Per-`card_id` coalescing of high-frequency resize/move tasks with monotonically increasing `rev`.
 * 2. Versioned atomic disk replacement:
 *      write `<card_id>_v<rev>.png.tmp` + fsync
 *      -> atomic rename to `<card_id>_v<rev>.png`
 *      -> SQLite WAL transaction updating `anchors.payload_json`
 *      -> delete old image only after DB commit succeeds.
 * 3. Safe failure rollback (cleans `.tmp`, preserves old image, rolls back in-memory state).
 * 4. Post-commit asset deletion when permanently deleting a card.
 * 5. Background startup cleanup of stale `.tmp` files and unreferenced orphan PNGs.
 */
class RegionAssetStore(
    private val vaultPaths: VaultPaths,
    private val executor: ExecutorService = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "gloss-region-asset-io").apply { isDaemon = true }
    }
) {
    private val revisionCounter = AtomicLong(0L)
    private val latestPendingByCard = ConcurrentHashMap<String, RegionPersistRequest>()
    private val latestCommittedRevByCard = ConcurrentHashMap<String, Long>()
    private val deletedCards = ConcurrentHashMap.newKeySet<String>()

    fun nextRevision(): Long = revisionCounter.incrementAndGet()

    /**
     * Generates a Desktop-compatible `imageBlobHash` (`<card_id>_v<rev>`),
     * mapping directly to `<vault_dir>/.glossgraph/assets/<card_id>_v<rev>.png`.
     */
    fun versionedBlobHash(cardId: String, rev: Long): String {
        val safeCardId = cardId.replace(Regex("[^A-Za-z0-9_-]"), "_")
        return "${safeCardId}_v$rev"
    }

    /**
     * Enqueues a region update on the single-threaded serial queue.
     * Multiple rapid updates for the same `cardId` coalesce so only the newest `rev` writes to disk.
     */
    fun enqueueRegionUpdate(request: RegionPersistRequest): Future<*> {
        deletedCards.remove(request.cardId)
        latestPendingByCard.compute(request.cardId) { _, existing ->
            if (existing == null || request.rev >= existing.rev) request else existing
        }
        return executor.submit {
            val latest = latestPendingByCard[request.cardId] ?: return@submit
            // Skip stale queued tasks superseded by a newer revision for the same card
            if (latest.rev != request.rev) return@submit
            val committedRev = latestCommittedRevByCard[request.cardId] ?: 0L
            if (request.rev <= committedRev || request.cardId in deletedCards) {
                latestPendingByCard.remove(request.cardId, latest)
                return@submit
            }

            latestPendingByCard.remove(request.cardId, latest)
            executeAtomicUpdate(latest)
        }
    }

    private fun executeAtomicUpdate(request: RegionPersistRequest) {
        vaultPaths.ensureDirectories()
        var newBlobHash = versionedBlobHash(request.cardId, request.rev)
        if (newBlobHash == request.previousBlobHash) {
            var bumpedRev = nextRevision()
            while (versionedBlobHash(request.cardId, bumpedRev) == request.previousBlobHash) {
                bumpedRev = nextRevision()
            }
            newBlobHash = versionedBlobHash(request.cardId, bumpedRev)
        }
        val tmpFile = File(vaultPaths.assetsDir, "$newBlobHash.png.tmp")
        val targetFile = vaultPaths.assetFileForHash(newBlobHash)
        var renamed = false

        try {
            // Step 1: Write `.tmp` and flush to OS page cache / storage
            FileOutputStream(tmpFile).use { fos ->
                request.encodePng(fos)
                fos.flush()
                runCatching { fos.fd.sync() }
            }
            if (!tmpFile.exists() || tmpFile.length() == 0L) {
                throw IOException("Encoded screenshot tmp file is empty: ${tmpFile.name}")
            }

            // Step 2: Atomic rename `.tmp` -> `<card_id>_v<rev>.png`
            atomicMoveFile(tmpFile, targetFile)
            renamed = true

            // Check if card was permanently deleted while encoding
            if (request.cardId in deletedCards) {
                targetFile.delete()
                return
            }

            // Step 3: Commit SQLite WAL transaction updating `normRect` and `imageBlobHash`
            request.persistDbTransaction(newBlobHash)
            latestCommittedRevByCard[request.cardId] = request.rev

            // Step 4: Only AFTER DB transaction commits, delete obsolete image file
            if (request.previousBlobHash.isNotBlank() && request.previousBlobHash != newBlobHash) {
                val oldFile = vaultPaths.assetFileForHash(request.previousBlobHash)
                if (oldFile.exists()) {
                    oldFile.delete()
                }
            }

            request.onCommitted(newBlobHash, request.rev)
        } catch (err: Throwable) {
            // Rollback disk artifacts without touching the previously committed image
            if (tmpFile.exists()) {
                tmpFile.delete()
            }
            if (renamed && targetFile.exists()) {
                targetFile.delete()
            }
            request.onFailureRollback(request.previousNormRect, request.previousBlobHash, err)
        }
    }

    /**
     * Permanently deletes disk PNGs after the card-deletion SQLite transaction has committed.
     * Cancels any coalesced pending resize writes for `cardId` so deleted assets are never resurrected.
     */
    fun enqueueCardAssetDeletion(
        cardId: String,
        blobHashesToDelete: Collection<String>,
        onTextureEvict: (blobHash: String) -> Unit = {}
    ): Future<*> {
        deletedCards.add(cardId)
        latestPendingByCard.remove(cardId)
        return executor.submit {
            for (hash in blobHashesToDelete) {
                if (hash.isBlank()) continue
                onTextureEvict(hash)
                val primary = vaultPaths.assetFileForHash(hash)
                if (primary.exists()) primary.delete()
                val blobFallback = File(vaultPaths.blobsDir, "$hash.png")
                if (blobFallback.exists()) blobFallback.delete()
            }
            // Also clean any lingering tmp files matching this card
            val safeCardPrefix = "${cardId.replace(Regex("[^A-Za-z0-9_-]"), "_")}_v"
            vaultPaths.assetsDir.listFiles()?.forEach { file ->
                if (file.name.startsWith(safeCardPrefix) && file.name.endsWith(".tmp")) {
                    file.delete()
                }
            }
        }
    }

    /**
     * Scans `.glossgraph/assets/` on workspace startup in the background serial queue,
     * deleting leftover `.tmp` files and orphan `.png` files not referenced by any DB anchor.
     */
    fun enqueueStartupCleanup(
        referencedBlobHashes: Set<String>,
        onComplete: (StartupCleanupReport) -> Unit = {}
    ): Future<StartupCleanupReport> = executor.submit<StartupCleanupReport> {
        vaultPaths.ensureDirectories()
        val deletedTemps = mutableListOf<String>()
        val deletedOrphans = mutableListOf<String>()

        val files = vaultPaths.assetsDir.listFiles().orEmpty()
        for (file in files) {
            if (!file.isFile) continue
            when {
                file.name.endsWith(".tmp") -> {
                    if (file.delete()) deletedTemps.add(file.name)
                }
                file.name.endsWith(".png") -> {
                    val hash = file.name.removeSuffix(".png")
                    if (hash !in referencedBlobHashes) {
                        if (file.delete()) deletedOrphans.add(file.name)
                    }
                }
            }
        }
        val report = StartupCleanupReport(deletedTemps, deletedOrphans)
        onComplete(report)
        report
    }

    fun shutdown() {
        executor.shutdown()
    }

    private fun atomicMoveFile(source: File, target: File) {
        try {
            Files.move(
                source.toPath(),
                target.toPath(),
                StandardCopyOption.ATOMIC_MOVE,
                StandardCopyOption.REPLACE_EXISTING
            )
        } catch (_: UnsupportedOperationException) {
            Files.move(source.toPath(), target.toPath(), StandardCopyOption.REPLACE_EXISTING)
        } catch (_: IOException) {
            if (target.exists()) target.delete()
            if (!source.renameTo(target)) {
                throw IOException("Atomic rename failed: ${source.name} -> ${target.name}")
            }
        }
    }
}
