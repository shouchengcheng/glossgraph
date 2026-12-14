package com.glossgraph.android.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.PointMode
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isAltPressed
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.zIndex
import com.glossgraph.android.LiveRegionPreview
import com.glossgraph.android.ReparentPickState
import com.glossgraph.android.ReparentPlacement
import com.glossgraph.android.core.*
import com.glossgraph.android.graph.estimateNodeSizeForRegionCard
import com.glossgraph.android.ui.mindmap.*
import com.glossgraph.android.ui.theme.GlossColors
import com.glossgraph.android.ui.workspace.WorkspaceLayoutRules
import java.io.File
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.withContext

/**
 * 60/120FPS Zero-Recomposition Infinite MindMap Forest Canvas with Dual-Track Relation UX.
 *
 * - Camera `(panX, panY, zoom)` is applied strictly inside `Modifier.graphicsLayer` / DrawScope
 *   (0 recompositions during pan/pinch/fling).
 * - Unified `awaitEachGesture` handles 1-finger pan, 2-finger centroid zoom (`0.15x..4.0x`),
 *   smooth 2-to-1 finger handoff, and `splineBasedDecay` inertial fling.
 * - Dual-track node relation adjustment:
 *   1. Single-step in-place adjust bar (`↑ / ↓ / → / ← / 脱离 / 重挂`).
 *   2. Cross-branch `ReparentPicking` state machine (top non-blocking banner, source + descendants
 *      dimmed to `0.25f` alpha & unclickable, viewport-clamped 3-way target popover).
 *   3. Long-press multi-select batch toolbar (`成组 / 批量重挂 / 批量脱离`) + external keyboard
 *      shortcuts (`Alt+↑/↓`, `Tab`, `Shift+Tab`, `Esc`).
 */
@Composable
fun MindMapCanvas(
    snapshot: WorkspaceSnapshot,
    selectedNodeId: String?,
    multiSelectedNodeIds: Set<String> = emptySet(),
    reparentState: ReparentPickState? = null,
    highlightedNodeId: String? = null,
    showBacklinks: Boolean,
    showNotes: Boolean,
    selectedTagFilter: String? = null,
    onSelectNode: (String) -> Unit,
    onLongPressNode: (String) -> Unit = {},
    onClearSelection: () -> Unit = {},
    onMoveNode: (String, Float, Float) -> Unit,
    onJumpToSource: (String) -> Unit,
    onAutoTidyLayout: () -> Unit = {},
    onToggleNotes: () -> Unit = {},
    onToggleBacklinks: () -> Unit = {},
    onSelectTagFilter: (String?) -> Unit = {},
    onStepMoveUp: (String) -> Unit = {},
    onStepMoveDown: (String) -> Unit = {},
    onIndentNode: (String) -> Unit = {},
    onOutdentNode: (String) -> Unit = {},
    onDetachNode: (String) -> Unit = {},
    onStartReparent: (Set<String>) -> Unit = {},
    onSelectReparentTarget: (String?) -> Unit = {},
    onCommitReparentAsRoot: () -> Unit = {},
    onCommitReparentOntoTarget: (String, ReparentPlacement) -> Unit = { _, _ -> },
    onCancelReparent: () -> Unit = {},
    onGroupSelected: () -> Unit = {},
    onBatchDetachSelected: () -> Unit = {},
    onClearMultiSelect: () -> Unit = {},
    resolveAssetFile: (String) -> File? = { null },
    liveRegionPreviews: Map<String, LiveRegionPreview> = emptyMap(),
    textureCache: RegionBitmapTextureCache? = null,
    textureVersionByHash: Map<String, Long> = emptyMap(),
    camera: MindMapCameraState = remember { MindMapCameraState() },
    modifier: Modifier = Modifier
) {
    val density = LocalDensity.current
    val coroutineScope = rememberCoroutineScope()
    var viewportSize by remember { mutableStateOf(IntSize.Zero) }

    val nodeList = remember(snapshot.mindMapNodes) { snapshot.mindMapNodes.values.toList() }
    val nodeByCard = remember(snapshot.mindMapNodes) {
        snapshot.mindMapNodes.values.associateBy { it.cardId }
    }
    val availableTags = remember(snapshot.cards) {
        snapshot.cards.values.flatMap { it.tags }.distinct().sorted()
    }
    val nodeEstimatedSizes = remember(snapshot, showNotes) {
        nodeList.associate { node ->
            val card = snapshot.cards[node.cardId]
            val primaryAnchor = card?.let { snapshot.resolvableSourceAnchor(it) }
            val regionRect = (primaryAnchor?.payload as? AnchorPayload.Region)?.normRect
            node.id to estimateNodeSizeForRegionCard(
                card = card,
                regionRect = regionRect,
                showNotes = showNotes
            )
        }
    }

    // O(1) Uniform Grid spatial index rebuilt only when node topology/sizes change (never during pan/zoom)
    val spatialIndex = remember(nodeList, nodeEstimatedSizes) {
        val entries = nodeList.map { n ->
            val sz = nodeEstimatedSizes[n.id]
            val w = sz?.width ?: 240f
            val h = sz?.height ?: 120f
            SpatialNodeEntry(
                id = n.id,
                left = n.x,
                top = n.y,
                right = n.x + w,
                bottom = n.y + h
            )
        }
        UniformGridSpatialIndex.fromEntries(entries)
    }

    val childrenByParentId = remember(nodeList) {
        nodeList.filter { it.parentId != null }.groupBy { it.parentId!! }
    }

    // Viewport-driven texture residency set (updated ONLY 180ms after camera settles -> 0 recomps during pan/zoom/fling)
    var residentNodeIds by remember { mutableStateOf<Set<String>?>(null) }
    LaunchedEffect(spatialIndex, viewportSize, snapshot.anchors, snapshot.cards, textureCache) {
        if (viewportSize.width <= 1 || viewportSize.height <= 1) return@LaunchedEffect
        snapshotFlow { Triple(camera.panX, camera.panY, camera.zoom) }
            .collectLatest { (px, py, z) ->
                if (residentNodeIds != null) {
                    delay(180L)
                }
                val cam = CameraTransform(panX = px, panY = py, zoom = z)
                val residencyRect = RegionTextureDecodePolicy.computeResidencyWorldRect(
                    camera = cam,
                    viewportWidthPx = viewportSize.width.toFloat(),
                    viewportHeightPx = viewportSize.height.toFloat(),
                    screenMarginFactor = RegionTextureDecodePolicy.RESIDENCY_SCREEN_MARGIN_FACTOR
                )
                val nextResident = spatialIndex.queryRect(residencyRect)
                if (nextResident != residentNodeIds) {
                    residentNodeIds = nextResident
                }
                if (textureCache != null) {
                    val activeHashes = HashSet<String>(nextResident.size)
                    for (nodeId in nextResident) {
                        val node = snapshot.mindMapNodes[nodeId] ?: continue
                        val card = snapshot.cards[node.cardId] ?: continue
                        val anchor = snapshot.resolvableSourceAnchor(card) ?: continue
                        val region = anchor.payload as? AnchorPayload.Region ?: continue
                        if (region.imageBlobHash.isNotBlank()) {
                            activeHashes.add(region.imageBlobHash)
                        }
                    }
                    textureCache.retainOnly(activeHashes)
                }
            }
    }

    val reusablePath = remember { Path() }
    val reusableDots = remember { ArrayList<Offset>(512) }
    val dashEffect = remember { PathEffect.dashPathEffect(floatArrayOf(10f, 8f), 0f) }

    val fitToView = remember(nodeList, nodeEstimatedSizes, viewportSize, camera) {
        {
            if (nodeList.isNotEmpty() && viewportSize.width > 1 && viewportSize.height > 1) {
                var minX = Float.POSITIVE_INFINITY
                var minY = Float.POSITIVE_INFINITY
                var maxX = Float.NEGATIVE_INFINITY
                var maxY = Float.NEGATIVE_INFINITY
                for (n in nodeList) {
                    val sz = nodeEstimatedSizes[n.id]
                    val w = sz?.width ?: 240f
                    val h = sz?.height ?: 120f
                    if (n.x < minX) minX = n.x
                    if (n.y < minY) minY = n.y
                    if (n.x + w > maxX) maxX = n.x + w
                    if (n.y + h > maxY) maxY = n.y + h
                }
                val fitted = MindMapCameraMath.computeFitToView(
                    contentBounds = WorldRect(minX, minY, maxX, maxY),
                    viewportWidthPx = viewportSize.width.toFloat(),
                    viewportHeightPx = viewportSize.height.toFloat()
                )
                camera.setTransform(fitted)
            }
        }
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .clipToBounds()
            .background(GlossColors.SurfaceCanvas)
            .focusable()
            .onPreviewKeyEvent { keyEvent ->
                if (keyEvent.type != KeyEventType.KeyDown) return@onPreviewKeyEvent false
                when {
                    keyEvent.key == Key.Escape -> {
                        when {
                            reparentState != null -> { onCancelReparent(); true }
                            multiSelectedNodeIds.isNotEmpty() -> { onClearMultiSelect(); true }
                            selectedNodeId != null -> { onClearSelection(); true }
                            else -> false
                        }
                    }
                    selectedNodeId != null && keyEvent.isAltPressed && keyEvent.key == Key.DirectionUp -> {
                        onStepMoveUp(selectedNodeId); true
                    }
                    selectedNodeId != null && keyEvent.isAltPressed && keyEvent.key == Key.DirectionDown -> {
                        onStepMoveDown(selectedNodeId); true
                    }
                    selectedNodeId != null && keyEvent.key == Key.Tab && keyEvent.isShiftPressed -> {
                        onOutdentNode(selectedNodeId); true
                    }
                    selectedNodeId != null && keyEvent.key == Key.Tab -> {
                        onIndentNode(selectedNodeId); true
                    }
                    else -> false
                }
            }
            .onSizeChanged { viewportSize = it }
            .mindMapCameraGestures(
                camera = camera,
                coroutineScope = coroutineScope,
                density = density,
                onTapEmpty = {
                    if (reparentState?.candidateTargetNodeId != null) {
                        onSelectReparentTarget(null)
                    } else if (reparentState == null) {
                        onClearSelection()
                    }
                }
            )
    ) {
        // Draw-phase-only dot grid + frustum-culled edges & backlinks
        Canvas(modifier = Modifier.fillMaxSize()) {
            val panX = camera.panX
            val panY = camera.panY
            val zoom = camera.zoom
            val camSnapshot = CameraTransform(panX = panX, panY = panY, zoom = zoom)
            val visibleWorld = MindMapCameraMath.computeVisibleWorldRect(
                camera = camSnapshot,
                viewportWidthPx = size.width,
                viewportHeightPx = size.height
            )

            val rawStep = 28f * zoom
            val step = when {
                rawStep < 14f -> rawStep * 2f
                rawStep > 64f -> rawStep * 0.5f
                else -> rawStep
            }.coerceAtLeast(14f)
            val startX = ((panX % step) + step) % step
            val startY = ((panY % step) + step) % step
            reusableDots.clear()
            var gx = startX
            while (gx < size.width) {
                var gy = startY
                while (gy < size.height) {
                    reusableDots.add(Offset(gx, gy))
                    gy += step
                }
                gx += step
            }
            if (reusableDots.isNotEmpty()) {
                drawPoints(
                    points = reusableDots,
                    pointMode = PointMode.Points,
                    color = GlossColors.BorderSubtle,
                    strokeWidth = 2.5f,
                    cap = StrokeCap.Round
                )
            }

            // O(1) UniformGrid frustum query for visible tree edges (avoids O(N) full-node loop)
            val strokeWidth = (2f * zoom).coerceIn(1f, 3.5f)
            val visibleNodeIds = spatialIndex.queryRect(visibleWorld)
            val drawnEdgeChildren = HashSet<String>(visibleNodeIds.size * 2)
            for (visibleId in visibleNodeIds) {
                val visibleNode = snapshot.mindMapNodes[visibleId] ?: continue
                // Edge from visibleNode's parent -> visibleNode
                val parentId = visibleNode.parentId
                if (parentId != null && drawnEdgeChildren.add(visibleNode.id)) {
                    val parent = snapshot.mindMapNodes[parentId]
                    if (parent != null && !parent.collapsed) {
                        val parentW = nodeEstimatedSizes[parent.id]?.width ?: 240f
                        val parentH = nodeEstimatedSizes[parent.id]?.height ?: 96f
                        val childH = nodeEstimatedSizes[visibleNode.id]?.height ?: 96f
                        val wx1 = parent.x + parentW
                        val wy1 = parent.y + parentH * 0.5f
                        val wx2 = visibleNode.x
                        val wy2 = visibleNode.y + childH * 0.5f
                        val sx1 = wx1 * zoom + panX
                        val sy1 = wy1 * zoom + panY
                        val sx2 = wx2 * zoom + panX
                        val sy2 = wy2 * zoom + panY
                        val midX = (sx1 + sx2) * 0.5f
                        reusablePath.reset()
                        reusablePath.moveTo(sx1, sy1)
                        reusablePath.cubicTo(midX, sy1, midX, sy2, sx2, sy2)
                        drawPath(
                            path = reusablePath,
                            color = GlossColors.EdgeStroke,
                            style = Stroke(width = strokeWidth)
                        )
                    }
                }
                // Edges from visibleNode -> its direct children
                if (!visibleNode.collapsed) {
                    val children = childrenByParentId[visibleNode.id]
                    if (children != null) {
                        val parentW = nodeEstimatedSizes[visibleNode.id]?.width ?: 240f
                        val parentH = nodeEstimatedSizes[visibleNode.id]?.height ?: 96f
                        for (child in children) {
                            if (!drawnEdgeChildren.add(child.id)) continue
                            val childH = nodeEstimatedSizes[child.id]?.height ?: 96f
                            val wx1 = visibleNode.x + parentW
                            val wy1 = visibleNode.y + parentH * 0.5f
                            val wx2 = child.x
                            val wy2 = child.y + childH * 0.5f
                            val sx1 = wx1 * zoom + panX
                            val sy1 = wy1 * zoom + panY
                            val sx2 = wx2 * zoom + panX
                            val sy2 = wy2 * zoom + panY
                            val midX = (sx1 + sx2) * 0.5f
                            reusablePath.reset()
                            reusablePath.moveTo(sx1, sy1)
                            reusablePath.cubicTo(midX, sy1, midX, sy2, sx2, sy2)
                            drawPath(
                                path = reusablePath,
                                color = GlossColors.EdgeStroke,
                                style = Stroke(width = strokeWidth)
                            )
                        }
                    }
                }
            }

            if (showBacklinks) {
                for (link in snapshot.cardLinks.values) {
                    val src = nodeByCard[link.sourceId] ?: continue
                    val dst = nodeByCard[link.targetId] ?: continue
                    val srcW = nodeEstimatedSizes[src.id]?.width ?: 240f
                    val srcH = nodeEstimatedSizes[src.id]?.height ?: 96f
                    val dstW = nodeEstimatedSizes[dst.id]?.width ?: 240f
                    val dstH = nodeEstimatedSizes[dst.id]?.height ?: 96f

                    val wx1 = src.x + srcW * 0.5f
                    val wy1 = src.y + srcH * 0.5f
                    val wx2 = dst.x + dstW * 0.5f
                    val wy2 = dst.y + dstH * 0.5f
                    if (!MindMapCameraMath.edgeIntersectsViewport(wx1, wy1, wx2, wy2, visibleWorld, 120f)) {
                        continue
                    }

                    val p0 = Offset(wx1 * zoom + panX, wy1 * zoom + panY)
                    val p1 = Offset(wx2 * zoom + panX, wy2 * zoom + panY)
                    val ctrl = Offset((p0.x + p1.x) * 0.5f, minOf(p0.y, p1.y) - 64f * zoom)
                    reusablePath.reset()
                    reusablePath.moveTo(p0.x, p0.y)
                    reusablePath.quadraticTo(ctrl.x, ctrl.y, p1.x, p1.y)
                    drawPath(
                        path = reusablePath,
                        color = GlossColors.Accent.copy(alpha = 0.72f),
                        style = Stroke(width = 1.6f, pathEffect = dashEffect)
                    )
                }
            }
        }

        // Unified GPU-transformed world layer (camera read strictly inside graphicsLayer)
        Box(
            modifier = Modifier
                .fillMaxSize()
                .graphicsLayer {
                    translationX = camera.panX
                    translationY = camera.panY
                    scaleX = camera.zoom
                    scaleY = camera.zoom
                    transformOrigin = TransformOrigin(0f, 0f)
                }
        ) {
            for (node in nodeList) {
                val card = snapshot.cards[node.cardId] ?: continue
                key(node.id) {
                    val estSize = nodeEstimatedSizes[node.id]
                    val isForbiddenReparent = reparentState?.forbiddenNodeIds?.contains(node.id) == true
                    val isCandidateTarget = reparentState?.candidateTargetNodeId == node.id
                    val isMultiSelected = node.id in multiSelectedNodeIds
                    val isHighlighted = node.id == highlightedNodeId
                    val baseFilterAlpha = WorkspaceLayoutRules.nodeFilterAlpha(card, selectedTagFilter)
                    val effectiveAlpha = if (isForbiddenReparent) {
                        minOf(baseFilterAlpha, 0.25f)
                    } else {
                        baseFilterAlpha
                    }

                    MindMapCardNodeItem(
                        node = node,
                        card = card,
                        snapshot = snapshot,
                        isSelected = node.id == selectedNodeId || isMultiSelected || isCandidateTarget,
                        isHighlighted = isHighlighted,
                        isForbiddenTarget = isForbiddenReparent,
                        reparentPickingActive = reparentState != null,
                        multiSelectActive = multiSelectedNodeIds.isNotEmpty(),
                        showNotes = showNotes,
                        effectiveAlpha = effectiveAlpha,
                        estimatedWidthWorld = estSize?.width ?: 240f,
                        estimatedHeightWorld = estSize?.height ?: 120f,
                        isTextureResident = residentNodeIds == null || node.id in residentNodeIds!!,
                        viewportSizeProvider = { viewportSize },
                        camera = camera,
                        livePreview = liveRegionPreviews[card.id],
                        textureCache = textureCache,
                        textureVersionByHash = textureVersionByHash,
                        resolveAssetFile = resolveAssetFile,
                        onTapNode = {
                            if (reparentState != null) {
                                if (!isForbiddenReparent) {
                                    onSelectReparentTarget(node.id)
                                }
                            } else if (multiSelectedNodeIds.isNotEmpty()) {
                                onLongPressNode(node.id)
                            } else {
                                onSelectNode(node.id)
                            }
                        },
                        onMoveNode = onMoveNode,
                        onJumpToSource = onJumpToSource
                    )
                }
            }
        }

        // Top Non-Blocking ReparentPicking Guide Banner
        if (reparentState != null) {
            MindMapReparentBanner(
                reparentState = reparentState,
                onSetAsRoot = onCommitReparentAsRoot,
                onCancel = onCancelReparent,
                modifier = Modifier.align(Alignment.TopCenter)
            )
        }

        // Viewport-Clamped 3-Way Placement Popover for Candidate Target Node B
        // Snapshot camera only when candidateId changes so panning/zooming never triggers recomposition
        val candidateId = reparentState?.candidateTargetNodeId
        val candidateNode = candidateId?.let { snapshot.mindMapNodes[it] }
        if (reparentState != null && candidateNode != null && viewportSize.width > 1) {
            val anchoredCamera = remember(candidateId, viewportSize) { camera.snapshot() }
            val cSize = nodeEstimatedSizes[candidateNode.id]
            val worldCenterX = candidateNode.x + (cSize?.width ?: 240f) * 0.5f
            val worldTopY = candidateNode.y
            val (screenCenterX, screenCenterY) = MindMapCameraMath.worldToScreen(
                worldX = worldCenterX,
                worldY = worldTopY,
                camera = anchoredCamera
            )
            val targetCard = snapshot.cards[candidateNode.cardId]
            MindMapReparentPlacementPopover(
                targetScreenX = screenCenterX,
                targetScreenY = screenCenterY,
                viewportSize = viewportSize,
                targetLabel = targetCard?.displayLabel() ?: candidateNode.id,
                onSelectPlacement = { placement ->
                    onCommitReparentOntoTarget(candidateNode.id, placement)
                },
                onDismiss = { onSelectReparentTarget(null) }
            )
        }

        // Bottom Controls Stack: Multi-Select Batch Bar OR Single-Step Adjust Bar + Floating Capsule
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            modifier = Modifier.align(Alignment.BottomCenter)
        ) {
            if (multiSelectedNodeIds.isNotEmpty() && reparentState == null) {
                MindMapMultiSelectBar(
                    selectedCount = multiSelectedNodeIds.size,
                    onGroup = onGroupSelected,
                    onBatchReparent = { onStartReparent(multiSelectedNodeIds) },
                    onBatchDetach = onBatchDetachSelected,
                    onClear = onClearMultiSelect
                )
            } else if (selectedNodeId != null && reparentState == null && snapshot.mindMapNodes.containsKey(selectedNodeId)) {
                MindMapSingleStepAdjustBar(
                    canMoveUp = MindMapRelationOps.canMoveUp(snapshot, selectedNodeId),
                    canMoveDown = MindMapRelationOps.canMoveDown(snapshot, selectedNodeId),
                    canIndent = MindMapRelationOps.canIndent(snapshot, selectedNodeId),
                    canOutdent = MindMapRelationOps.canOutdent(snapshot, selectedNodeId),
                    canDetach = MindMapRelationOps.canDetach(snapshot, selectedNodeId),
                    onMoveUp = { onStepMoveUp(selectedNodeId) },
                    onMoveDown = { onStepMoveDown(selectedNodeId) },
                    onIndent = { onIndentNode(selectedNodeId) },
                    onOutdent = { onOutdentNode(selectedNodeId) },
                    onDetach = { onDetachNode(selectedNodeId) },
                    onStartReparent = { onStartReparent(setOf(selectedNodeId)) },
                    onEnterMultiSelect = { onLongPressNode(selectedNodeId) }
                )
            }

            MindMapFloatingControls(
                camera = camera,
                showNotes = showNotes,
                showBacklinks = showBacklinks,
                availableTags = availableTags,
                selectedTagFilter = selectedTagFilter,
                onFitToView = fitToView,
                onResetZoom = {
                    camera.resetZoomAroundViewportCenter(
                        viewportWidthPx = viewportSize.width.toFloat(),
                        viewportHeightPx = viewportSize.height.toFloat()
                    )
                },
                onAutoTidyLayout = onAutoTidyLayout,
                onToggleNotes = onToggleNotes,
                onToggleBacklinks = onToggleBacklinks,
                onSelectTagFilter = onSelectTagFilter
            )
        }
    }
}

@Composable
private fun MindMapCardNodeItem(
    node: MindMapNode,
    card: Card,
    snapshot: WorkspaceSnapshot,
    isSelected: Boolean,
    isHighlighted: Boolean,
    isForbiddenTarget: Boolean,
    reparentPickingActive: Boolean,
    multiSelectActive: Boolean,
    showNotes: Boolean,
    effectiveAlpha: Float,
    estimatedWidthWorld: Float,
    estimatedHeightWorld: Float,
    isTextureResident: Boolean,
    viewportSizeProvider: () -> IntSize,
    camera: MindMapCameraState,
    livePreview: LiveRegionPreview?,
    textureCache: RegionBitmapTextureCache?,
    textureVersionByHash: Map<String, Long>,
    resolveAssetFile: (String) -> File?,
    onTapNode: () -> Unit,
    onMoveNode: (String, Float, Float) -> Unit,
    onJumpToSource: (String) -> Unit
) {
    val accentColor = card.color?.let { GlossColors.annotationStroke(it) } ?: GlossColors.BorderStrong
    val latestNode by rememberUpdatedState(node)
    val latestOnTap by rememberUpdatedState(onTapNode)
    val latestOnMove by rememberUpdatedState(onMoveNode)
    val latestDragAllowed by rememberUpdatedState(!reparentPickingActive && !multiSelectActive && !isForbiddenTarget)

    val holdVisualState = remember(node.id) { CardHoldVisualState() }
    val hapticFeedback = LocalHapticFeedback.current
    val density = LocalDensity.current
    val coroutineScope = rememberCoroutineScope()
    val cardShape = RoundedCornerShape(10.dp)

    Box(
        modifier = Modifier
            .zIndex(if (holdVisualState.isDragging) 50f else if (isSelected) 10f else 0f)
            .offset { IntOffset(node.x.roundToInt(), node.y.roundToInt()) }
            .width(240.dp)
            .cardHoldToDrag(
                nodeId = node.id,
                enabled = !isForbiddenTarget,
                dragAllowedProvider = { latestDragAllowed },
                origWorldPositionProvider = { latestNode.x to latestNode.y },
                camera = camera,
                visualState = holdVisualState,
                hapticFeedback = hapticFeedback,
                coroutineScope = coroutineScope,
                density = density,
                onTapNode = { latestOnTap() },
                onCommitMove = { id, finalX, finalY -> latestOnMove(id, finalX, finalY) }
            )
            .graphicsLayer {
                val vp = viewportSizeProvider()
                val visibleWorld = MindMapCameraMath.computeVisibleWorldRect(
                    camera = camera.snapshot(),
                    viewportWidthPx = vp.width.toFloat().coerceAtLeast(1f),
                    viewportHeightPx = vp.height.toFloat().coerceAtLeast(1f)
                )
                val inView = MindMapCameraMath.intersectsViewport(
                    nodeX = node.x + holdVisualState.dragOffsetWorldX,
                    nodeY = node.y + holdVisualState.dragOffsetWorldY,
                    nodeWidth = estimatedWidthWorld,
                    nodeHeight = estimatedHeightWorld,
                    visibleWorld = visibleWorld
                )
                alpha = if (inView || holdVisualState.isDragging) effectiveAlpha else 0f
                translationX = holdVisualState.dragOffsetWorldX
                translationY = holdVisualState.dragOffsetWorldY
                val liftScale = if (holdVisualState.isDragging) {
                    CardHoldDragConstants.CARD_DRAG_LIFT_SCALE
                } else {
                    1f
                }
                scaleX = liftScale
                scaleY = liftScale
                shadowElevation = if (holdVisualState.isDragging) 14.dp.toPx() else 0f
                shape = cardShape
            }
            .background(GlossColors.SurfaceElevated, cardShape)
            .border(
                width = when {
                    isHighlighted -> 2.5.dp
                    isSelected -> 2.dp
                    else -> 1.dp
                },
                color = when {
                    isHighlighted -> GlossColors.Accent
                    isSelected -> GlossColors.Accent
                    else -> accentColor.copy(alpha = 0.65f)
                },
                shape = cardShape
            )
            .drawWithContent {
                drawContent()
                val charge = holdVisualState.chargeProgress
                if (charge > 0f && !holdVisualState.isDragging) {
                    // Minimalist low-saturation top-edge charge progress (200ms..500ms)
                    val barHeight = 2.5.dp.toPx()
                    val insetX = 8.dp.toPx()
                    val trackWidth = (size.width - insetX * 2f).coerceAtLeast(0f)
                    val radius = CornerRadius(barHeight * 0.5f, barHeight * 0.5f)
                    drawRoundRect(
                        color = GlossColors.BorderStrong.copy(alpha = 0.35f),
                        topLeft = Offset(insetX, 2.dp.toPx()),
                        size = Size(trackWidth, barHeight),
                        cornerRadius = radius
                    )
                    drawRoundRect(
                        color = GlossColors.Accent.copy(alpha = 0.55f),
                        topLeft = Offset(insetX, 2.dp.toPx()),
                        size = Size(trackWidth * charge, barHeight),
                        cornerRadius = radius
                    )
                }
                if (holdVisualState.isDragging) {
                    // Accent highlight stroke drawn in GPU phase on drag activation
                    val strokeW = 2.5.dp.toPx()
                    val r = 10.dp.toPx()
                    drawRoundRect(
                        color = GlossColors.Accent,
                        topLeft = Offset(strokeW * 0.5f, strokeW * 0.5f),
                        size = Size(size.width - strokeW, size.height - strokeW),
                        cornerRadius = CornerRadius(r, r),
                        style = Stroke(width = strokeW)
                    )
                }
            }
            .padding(12.dp)
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            val customTitle = card.customTitleTrimmed()
            if (customTitle != null) {
                Text(
                    text = customTitle,
                    color = GlossColors.TextPrimary,
                    fontSize = 13.sp,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
            }
            val primaryAnchor = snapshot.resolvableSourceAnchor(card)
            val regionPayload = primaryAnchor?.payload as? AnchorPayload.Region
            if (livePreview != null) {
                val aspect = ((livePreview.normRect.height * 1.35f) /
                    livePreview.normRect.width.coerceAtLeast(0.02f)).coerceIn(0.28f, 1.05f)
                val previewHeightDp = (212f * aspect).dp.coerceIn(52.dp, 184.dp)
                val pageImage = livePreview.sourcePageImage
                if (pageImage != null) {
                    Canvas(
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(previewHeightDp)
                            .clip(RoundedCornerShape(6.dp))
                            .background(GlossColors.PaperBg)
                    ) {
                        val srcX = (livePreview.normRect.x * pageImage.width).roundToInt()
                            .coerceIn(0, (pageImage.width - 1).coerceAtLeast(0))
                        val srcY = (livePreview.normRect.y * pageImage.height).roundToInt()
                            .coerceIn(0, (pageImage.height - 1).coerceAtLeast(0))
                        val srcW = (livePreview.normRect.width * pageImage.width).roundToInt()
                            .coerceIn(1, (pageImage.width - srcX).coerceAtLeast(1))
                        val srcH = (livePreview.normRect.height * pageImage.height).roundToInt()
                            .coerceIn(1, (pageImage.height - srcY).coerceAtLeast(1))
                        drawImage(
                            image = pageImage,
                            srcOffset = IntOffset(srcX, srcY),
                            srcSize = IntSize(srcW, srcH),
                            dstSize = IntSize(
                                size.width.roundToInt().coerceAtLeast(1),
                                size.height.roundToInt().coerceAtLeast(1)
                            )
                        )
                    }
                } else {
                    Box(
                        contentAlignment = Alignment.Center,
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(previewHeightDp)
                            .clip(RoundedCornerShape(6.dp))
                            .background(GlossColors.SurfaceSecondary)
                            .border(1.dp, GlossColors.Accent.copy(alpha = 0.6f), RoundedCornerShape(6.dp))
                    ) {
                        Text(
                            text = "实时框选 ${(livePreview.normRect.width * 100).roundToInt()}% × ${(livePreview.normRect.height * 100).roundToInt()}%",
                            color = GlossColors.TextSecondary,
                            fontSize = 11.sp
                        )
                    }
                }
            } else if (regionPayload != null) {
                val context = LocalContext.current
                val blobHash = regionPayload.imageBlobHash
                val versionTag = textureVersionByHash[blobHash] ?: 0L
                val cachedBitmap = remember(blobHash, versionTag, isTextureResident) {
                    if (isTextureResident) textureCache?.get(blobHash) else null
                }
                val cropBitmap by produceState<androidx.compose.ui.graphics.ImageBitmap?>(
                    initialValue = cachedBitmap,
                    key1 = blobHash,
                    key2 = versionTag,
                    key3 = isTextureResident
                ) {
                    if (!isTextureResident) {
                        value = null
                        return@produceState
                    }
                    if (cachedBitmap != null) {
                        value = cachedBitmap
                        return@produceState
                    }
                    value = withContext(Dispatchers.IO) {
                        val resolved = resolveAssetFile(blobHash)
                            ?: File(File(context.filesDir, "blobs"), "$blobHash.png")
                        if (resolved.exists()) {
                            textureCache?.decodeAndCacheFromFile(blobHash, resolved)
                                ?: RegionBitmapTextureCache.decodeDownsampledBitmap(resolved)?.asImageBitmap()
                        } else {
                            null
                        }
                    }
                }
                if (cropBitmap != null) {
                    Image(
                        bitmap = cropBitmap!!,
                        contentDescription = "区域截图 ${card.seqLabel()}",
                        contentScale = ContentScale.FillWidth,
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(max = 184.dp)
                            .clip(RoundedCornerShape(6.dp))
                    )
                }
            }
            if (card.excerptText.isNotBlank() || regionPayload == null) {
                Text(
                    text = card.excerptText.ifBlank { card.seqLabel() },
                    color = GlossColors.TextPrimary.copy(alpha = 0.9f),
                    fontSize = 12.sp,
                    lineHeight = 17.sp,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis
                )
            }
            if (showNotes && card.noteMarkdown.isNotBlank()) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(GlossColors.SurfaceSecondary, RoundedCornerShape(6.dp))
                        .padding(6.dp)
                ) {
                    Text(
                        text = card.noteMarkdown,
                        color = GlossColors.TextSecondary,
                        fontSize = 11.sp,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis
                    )
                }
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text(
                    text = buildString {
                        append(card.seqLabel())
                        if (primaryAnchor != null) {
                            append(" · P${primaryAnchor.pageIdx + 1}")
                        } else {
                            append(" · 无原文回溯")
                        }
                    },
                    color = GlossColors.TextTertiary,
                    fontSize = 11.sp
                )
                if (primaryAnchor != null && !reparentPickingActive) {
                    Box(
                        contentAlignment = Alignment.Center,
                        modifier = Modifier
                            .defaultMinSize(minWidth = 48.dp, minHeight = 36.dp)
                            .background(GlossColors.Accent.copy(alpha = 0.16f), RoundedCornerShape(8.dp))
                            .clickable { onJumpToSource(card.id) }
                            .padding(horizontal = 10.dp, vertical = 6.dp)
                    ) {
                        Text(
                            text = "回溯",
                            color = GlossColors.Accent,
                            fontSize = 11.sp,
                            fontWeight = FontWeight.Medium
                        )
                    }
                }
            }
        }
    }
}
