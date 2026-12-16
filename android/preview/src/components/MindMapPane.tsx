import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowDown,
  ArrowLeft,
  ArrowRight,
  ArrowUp,
  BookOpen,
  CheckSquare,
  ChevronDown,
  ChevronRight,
  Edit3,
  Eye,
  EyeOff,
  GitBranch,
  GitFork,
  Layers,
  LayoutGrid,
  Link2,
  Maximize2,
  Plus,
  Split,
  Tag,
  X,
} from 'lucide-react';
import {
  ANNOTATION_COLORS,
  MindMapNode,
  NormRect,
  WorkspaceSnapshot,
  cardAllAnchorIds,
  cardCustomTitleTrimmed,
  cardDisplayLabel,
  cardResolvableSourceAnchor,
  cardSeqLabel,
} from '../core/types';
import {
  buildForestIndex,
  buildLinkIndex,
  computeVisibleNodeIds,
  estimateNodeSize,
} from '../core/layout';
import {
  CameraTransform,
  applyCentroidZoomAndPan,
  computeFitToViewCamera,
  computeVisibleWorldRect,
  intersectsWorldViewport,
  nodeFilterAlpha,
  safeCentroidDelta,
  stepInertialFling,
  worldToScreen,
} from '../core/mindmapCamera';
import {
  canDetach,
  canIndent,
  canMoveDown,
  canMoveUp,
  canOutdent,
  collectSubtreeNodeIds,
  orderedSiblings,
} from '../core/mindmapRelations';
import {
  CARD_DRAG_LIFT_SCALE,
  CardHoldDragStateMachine,
  DEFAULT_CARD_DRAG_TOUCH_SLOP_PX,
  computeBacklinkWorldQuad,
  computeTreeEdgeWorldCubic,
  effectiveNodePosition,
  isEdgeIncidentToNode,
} from '../core/cardHoldDrag';
import { MarkdownRenderer } from './MarkdownRenderer';
import { RegionCropPreview } from './RegionCropPreview';

export type ReparentPlacement = 'asChild' | 'insertBefore' | 'insertAfter';

export interface ReparentPickState {
  sourceNodeIds: string[];
  forbiddenNodeIds: Set<string>;
  candidateTargetNodeId: string | null;
}

interface MindMapPaneProps {
  snapshot: WorkspaceSnapshot;
  selectedNodeId: string | null;
  multiSelectedNodeIds: string[];
  pulseNodeId: string | null;
  locateRequestSeq: number;
  showBacklinks: boolean;
  showNotes: boolean;
  selectedTagFilter: string | null;
  hoistRootId: string | null;
  liveRegionOverrides?: Record<string, NormRect>;
  onSelectNode: (nodeId: string | null) => void;
  onToggleMultiSelectNode: (nodeId: string) => void;
  onClearMultiSelect: () => void;
  onMoveNode: (nodeId: string, x: number, y: number, commitUndo: boolean) => void;
  onToggleCollapse: (nodeId: string) => void;
  onToggleBacklinks: () => void;
  onToggleNotes: () => void;
  onSelectTagFilter: (tag: string | null) => void;
  onToggleHoist: (nodeId: string | null) => void;
  onAutoTidyLayout: () => void;
  onAddChildNode: (parentNodeId: string | null) => void;
  onJumpToSource: (cardId: string) => void;
  onInspectCard: (cardId: string) => void;
  onStepMoveNode: (nodeId: string, delta: -1 | 1) => void;
  onIndentNode: (nodeId: string) => void;
  onOutdentNode: (nodeId: string) => void;
  onDetachNode: (nodeId: string) => void;
  onCommitReparent: (
    sourceNodeIds: string[],
    targetNodeId: string | null,
    placement: ReparentPlacement | 'root'
  ) => void;
  onGroupNodes: (nodeIds: string[]) => void;
  onBatchDetachNodes: (nodeIds: string[]) => void;
}

export const MindMapPane: React.FC<MindMapPaneProps> = ({
  snapshot,
  selectedNodeId,
  multiSelectedNodeIds,
  pulseNodeId,
  locateRequestSeq,
  showBacklinks,
  showNotes,
  selectedTagFilter,
  hoistRootId,
  liveRegionOverrides = {},
  onSelectNode,
  onToggleMultiSelectNode,
  onClearMultiSelect,
  onMoveNode,
  onToggleCollapse,
  onToggleBacklinks,
  onToggleNotes,
  onSelectTagFilter,
  onToggleHoist,
  onAutoTidyLayout,
  onAddChildNode,
  onJumpToSource,
  onInspectCard,
  onStepMoveNode,
  onIndentNode,
  onOutdentNode,
  onDetachNode,
  onCommitReparent,
  onGroupNodes,
  onBatchDetachNodes,
}) => {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const worldLayerRef = useRef<HTMLDivElement | null>(null);
  const zoomTextRef = useRef<HTMLSpanElement | null>(null);
  const nodeDomRefs = useRef<Record<string, HTMLDivElement | null>>({});
  const chargeBarRefs = useRef<Record<string, HTMLDivElement | null>>({});
  const treeEdgePathRefs = useRef<Record<string, SVGPathElement | null>>({});
  const backlinkPathRefs = useRef<Record<string, SVGPathElement | null>>({});
  const backlinkLabelRefs = useRef<Record<string, SVGTextElement | null>>({});

  // Zero-rerender GPU camera state mutated strictly outside React render cycle
  const cameraRef = useRef<CameraTransform>({ panX: 32, panY: 36, zoom: 0.92 });
  const flingRafRef = useRef<number>(0);
  const activePointersRef = useRef<Map<number, { x: number; y: number }>>(new Map());
  const prevPointerCountRef = useRef<number>(0);
  const prevCentroidRef = useRef<{ x: number; y: number } | null>(null);
  const prevPinchDistRef = useRef<number | null>(null);
  const velocitySamplesRef = useRef<Array<{ x: number; y: number; t: number }>>([]);
  const panMovedRef = useRef<boolean>(false);

  // 500ms hold-to-drag state machine & zero-rerender visual refs
  const holdMachineRef = useRef<CardHoldDragStateMachine>(new CardHoldDragStateMachine());
  const holdRafRef = useRef<number>(0);
  const [activeDragNodeId, setActiveDragNodeId] = useState<string | null>(null);
  const [reparentState, setReparentState] = useState<ReparentPickState | null>(null);
  const [tagMenuOpen, setTagMenuOpen] = useState(false);

  const forest = useMemo(() => buildForestIndex(snapshot), [snapshot]);
  const linkIndex = useMemo(() => buildLinkIndex(snapshot.cardLinks), [snapshot.cardLinks]);
  const visibleIds = useMemo(
    () => computeVisibleNodeIds(snapshot, hoistRootId),
    [snapshot, hoistRootId]
  );

  const visibleNodes = useMemo(
    () => Object.values(snapshot.mindMapNodes).filter((n) => visibleIds.has(n.id)),
    [snapshot.mindMapNodes, visibleIds]
  );

  const availableTags = useMemo(() => {
    const set = new Set<string>();
    Object.values(snapshot.cards).forEach((c) => c.tags.forEach((t) => set.add(t)));
    return Array.from(set).sort();
  }, [snapshot.cards]);

  const nodeSizes = useMemo(() => {
    const map: Record<string, { width: number; height: number }> = {};
    for (const n of visibleNodes) {
      const card = snapshot.cards[n.cardId];
      const primaryAnchor = card ? cardResolvableSourceAnchor(snapshot, card) : undefined;
      const regionPayload =
        primaryAnchor?.payload.kind === 'Region' ? primaryAnchor.payload : undefined;
      const activeRect =
        (primaryAnchor && liveRegionOverrides[primaryAnchor.id]) ?? regionPayload?.normRect;
      const hasVisualRegion = Boolean(regionPayload) || Boolean(card?.detachedImageDataUrl);
      map[n.id] = estimateNodeSize(
        card,
        hasVisualRegion,
        showNotes,
        activeRect,
        regionPayload?.pageAspectRatio ?? 1.25
      );
    }
    return map;
  }, [visibleNodes, snapshot, showNotes, liveRegionOverrides]);

  const nodeSizesRef = useRef(nodeSizes);
  nodeSizesRef.current = nodeSizes;
  const visibleNodesRef = useRef(visibleNodes);
  visibleNodesRef.current = visibleNodes;
  const snapshotRef = useRef(snapshot);
  snapshotRef.current = snapshot;
  const forestRef = useRef(forest);
  forestRef.current = forest;
  const nodeByCardIdRef = useRef<Record<string, MindMapNode>>({});

  // Apply GPU transform + screen-space modulo dot grid + frustum culling with ZERO React setState!
  const applyCameraToDom = useCallback(() => {
    const cam = cameraRef.current;
    const world = worldLayerRef.current;
    const container = containerRef.current;
    if (world) {
      world.style.transform = `translate3d(${cam.panX}px, ${cam.panY}px, 0) scale(${cam.zoom})`;
    }
    if (container) {
      let step = 28 * cam.zoom;
      if (step < 14) step *= 2;
      else if (step > 64) step *= 0.5;
      step = Math.max(14, step);
      const startX = ((cam.panX % step) + step) % step;
      const startY = ((cam.panY % step) + step) % step;
      container.style.backgroundSize = `${step}px ${step}px`;
      container.style.backgroundPosition = `${startX}px ${startY}px`;

      // World-space frustum culling directly on node DOM visibility
      const rect = container.getBoundingClientRect();
      if (rect.width > 1 && rect.height > 1) {
        const visibleWorld = computeVisibleWorldRect(cam, rect.width, rect.height, 140);
        for (const n of visibleNodesRef.current) {
          const dom = nodeDomRefs.current[n.id];
          if (!dom) continue;
          const sz = nodeSizesRef.current[n.id] ?? { width: 240, height: 100 };
          const inView = intersectsWorldViewport(n.x, n.y, sz.width, sz.height, visibleWorld);
          dom.style.visibility = inView ? 'visible' : 'hidden';
        }
      }
    }
    if (zoomTextRef.current) {
      zoomTextRef.current.textContent = `${Math.round(cam.zoom * 100)}%`;
    }
  }, []);

  const cancelFling = useCallback(() => {
    if (flingRafRef.current) {
      window.cancelAnimationFrame(flingRafRef.current);
      flingRafRef.current = 0;
    }
  }, []);

  const startInertialFling = useCallback(
    (initialVx: number, initialVy: number) => {
      cancelFling();
      let vx = initialVx;
      let vy = initialVy;
      let lastTime = performance.now();
      const tick = (now: number) => {
        const dt = Math.min(0.05, Math.max(0.004, (now - lastTime) / 1000));
        lastTime = now;
        const step = stepInertialFling(vx, vy, dt);
        cameraRef.current = {
          ...cameraRef.current,
          panX: cameraRef.current.panX + step.dx,
          panY: cameraRef.current.panY + step.dy,
        };
        applyCameraToDom();
        vx = step.nextVx;
        vy = step.nextVy;
        if (!step.done) {
          flingRafRef.current = window.requestAnimationFrame(tick);
        } else {
          flingRafRef.current = 0;
        }
      };
      flingRafRef.current = window.requestAnimationFrame(tick);
    },
    [applyCameraToDom, cancelFling]
  );

  const fitView = useCallback(() => {
    cancelFling();
    const el = containerRef.current;
    if (!el || visibleNodes.length === 0) return;
    const rect = el.getBoundingClientRect();
    let minX = Infinity;
    let minY = Infinity;
    let maxX = -Infinity;
    let maxY = -Infinity;
    for (const n of visibleNodes) {
      const sz = nodeSizes[n.id] ?? { width: 240, height: 96 };
      minX = Math.min(minX, n.x);
      minY = Math.min(minY, n.y);
      maxX = Math.max(maxX, n.x + sz.width);
      maxY = Math.max(maxY, n.y + sz.height);
    }
    cameraRef.current = computeFitToViewCamera(
      { left: minX, top: minY, right: maxX, bottom: maxY },
      rect.width,
      rect.height
    );
    applyCameraToDom();
  }, [applyCameraToDom, cancelFling, nodeSizes, visibleNodes]);

  const resetZoom100 = useCallback(() => {
    cancelFling();
    const el = containerRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const cx = rect.width * 0.5;
    const cy = rect.height * 0.5;
    const cur = cameraRef.current;
    const factor = 1.0 / cur.zoom;
    cameraRef.current = applyCentroidZoomAndPan(cur, cx, cy, factor, 0, 0);
    applyCameraToDom();
  }, [applyCameraToDom, cancelFling]);

  const didInitialFitRef = useRef(false);
  useEffect(() => {
    if (didInitialFitRef.current) return;
    didInitialFitRef.current = true;
    const raf = window.requestAnimationFrame(() => fitView());
    return () => window.cancelAnimationFrame(raf);
  }, [fitView]);

  useEffect(() => {
    applyCameraToDom();
  }, [visibleNodes, nodeSizes, applyCameraToDom]);

  const stopHoldTicker = useCallback(() => {
    if (holdRafRef.current) {
      window.cancelAnimationFrame(holdRafRef.current);
      holdRafRef.current = 0;
    }
  }, []);

  const clearCardHoldVisual = useCallback((nodeId?: string | null) => {
    if (nodeId) {
      const bar = chargeBarRefs.current[nodeId];
      if (bar) {
        bar.style.opacity = '0';
        bar.style.transform = 'scaleX(0)';
      }
      const dom = nodeDomRefs.current[nodeId];
      if (dom) {
        dom.style.transform = '';
        dom.removeAttribute('data-hold-charge');
      }
    } else {
      Object.values(chargeBarRefs.current).forEach((bar) => {
        if (bar) {
          bar.style.opacity = '0';
          bar.style.transform = 'scaleX(0)';
        }
      });
      Object.values(nodeDomRefs.current).forEach((dom) => {
        if (dom) {
          dom.style.transform = '';
          dom.removeAttribute('data-hold-charge');
        }
      });
    }
  }, []);

  // Zero-rerender SVG edge syncing: update ONLY edges incident to the dragged node
  // (parent -> node, node -> children, and incoming/outgoing backlinks).
  const syncIncidentSvgEdges = useCallback(
    (dragNodeId: string, worldDx: number, worldDy: number) => {
      const snap = snapshotRef.current;
      const dragged = snap.mindMapNodes[dragNodeId];
      if (!dragged) return;
      const sizes = nodeSizesRef.current;
      const defaultSize = { width: 240, height: 96 };

      // 1. Parent -> dragged node tree edge
      if (dragged.parentId) {
        const parent = snap.mindMapNodes[dragged.parentId];
        const pathEl = treeEdgePathRefs.current[dragged.id];
        if (parent && pathEl) {
          const pSize = sizes[parent.id] ?? defaultSize;
          const cSize = sizes[dragged.id] ?? defaultSize;
          const pPos = effectiveNodePosition(parent.id, parent.x, parent.y, dragNodeId, worldDx, worldDy);
          const cPos = effectiveNodePosition(dragged.id, dragged.x, dragged.y, dragNodeId, worldDx, worldDy);
          const cubic = computeTreeEdgeWorldCubic(pPos, pSize.width, pSize.height, cPos, cSize.height);
          pathEl.setAttribute(
            'd',
            `M ${cubic.startX} ${cubic.startY} C ${cubic.ctrl1X} ${cubic.ctrl1Y}, ${cubic.ctrl2X} ${cubic.ctrl2Y}, ${cubic.endX} ${cubic.endY}`
          );
        }
      }

      // 2. Dragged node -> direct children tree edges
      const childIds = forestRef.current.childrenByParent[dragged.id] ?? [];
      if (childIds.length > 0) {
        const pSize = sizes[dragged.id] ?? defaultSize;
        const pPos = effectiveNodePosition(dragged.id, dragged.x, dragged.y, dragNodeId, worldDx, worldDy);
        for (const childId of childIds) {
          const child = snap.mindMapNodes[childId];
          const pathEl = treeEdgePathRefs.current[childId];
          if (!child || !pathEl) continue;
          const cSize = sizes[child.id] ?? defaultSize;
          const cPos = effectiveNodePosition(child.id, child.x, child.y, dragNodeId, worldDx, worldDy);
          const cubic = computeTreeEdgeWorldCubic(pPos, pSize.width, pSize.height, cPos, cSize.height);
          pathEl.setAttribute(
            'd',
            `M ${cubic.startX} ${cubic.startY} C ${cubic.ctrl1X} ${cubic.ctrl1Y}, ${cubic.ctrl2X} ${cubic.ctrl2Y}, ${cubic.endX} ${cubic.endY}`
          );
        }
      }

      // 3. Incoming & outgoing backlink curves + labels incident to dragged node
      const byCardId = nodeByCardIdRef.current;
      for (const link of Object.values(snap.cardLinks)) {
        const srcNode = byCardId[link.sourceId];
        const dstNode = byCardId[link.targetId];
        if (!srcNode || !dstNode) continue;
        if (!isEdgeIncidentToNode(srcNode.id, dstNode.id, dragNodeId)) continue;
        const pathEl = backlinkPathRefs.current[link.id];
        if (!pathEl) continue;
        const sSize = sizes[srcNode.id] ?? defaultSize;
        const dSize = sizes[dstNode.id] ?? defaultSize;
        const sPos = effectiveNodePosition(srcNode.id, srcNode.x, srcNode.y, dragNodeId, worldDx, worldDy);
        const dPos = effectiveNodePosition(dstNode.id, dstNode.x, dstNode.y, dragNodeId, worldDx, worldDy);
        const quad = computeBacklinkWorldQuad(
          sPos,
          sSize.width,
          sSize.height,
          dPos,
          dSize.width,
          dSize.height
        );
        pathEl.setAttribute(
          'd',
          `M ${quad.startX} ${quad.startY} Q ${quad.ctrlX} ${quad.ctrlY} ${quad.endX} ${quad.endY}`
        );
        const labelEl = backlinkLabelRefs.current[link.id];
        if (labelEl) {
          labelEl.setAttribute('x', String(quad.ctrlX));
          labelEl.setAttribute('y', String(quad.ctrlY + 26));
        }
      }
    },
    []
  );

  useEffect(() => {
    return () => {
      cancelFling();
      stopHoldTicker();
    };
  }, [cancelFling, stopHoldTicker]);

  // Center on located node when requested from Reader or Inspector
  useEffect(() => {
    if (locateRequestSeq === 0 || !selectedNodeId) return;
    const node = snapshot.mindMapNodes[selectedNodeId];
    const el = containerRef.current;
    if (!node || !el) return;
    cancelFling();
    const rect = el.getBoundingClientRect();
    const sz = nodeSizes[node.id] ?? { width: 240, height: 96 };
    const targetZoom = Math.max(cameraRef.current.zoom, 0.95);
    cameraRef.current = {
      zoom: targetZoom,
      panX: Math.round(rect.width * 0.5 - (node.x + sz.width * 0.5) * targetZoom),
      panY: Math.round(rect.height * 0.45 - (node.y + sz.height * 0.5) * targetZoom),
    };
    applyCameraToDom();
  }, [locateRequestSeq]);

  // External physical keyboard shortcuts (`Alt+↑/↓`, `Tab`, `Shift+Tab`, `Esc`)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const tag = (e.target as HTMLElement)?.tagName;
      if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return;
      if (e.key === 'Escape') {
        if (reparentState) {
          e.preventDefault();
          setReparentState(null);
        } else if (multiSelectedNodeIds.length > 0) {
          e.preventDefault();
          onClearMultiSelect();
        } else if (selectedNodeId) {
          e.preventDefault();
          onSelectNode(null);
        }
        return;
      }
      if (!selectedNodeId || reparentState) return;
      if (e.altKey && e.key === 'ArrowUp') {
        e.preventDefault();
        onStepMoveNode(selectedNodeId, -1);
      } else if (e.altKey && e.key === 'ArrowDown') {
        e.preventDefault();
        onStepMoveNode(selectedNodeId, 1);
      } else if (e.key === 'Tab') {
        e.preventDefault();
        if (e.shiftKey) onOutdentNode(selectedNodeId);
        else onIndentNode(selectedNodeId);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [
    reparentState,
    multiSelectedNodeIds.length,
    selectedNodeId,
    onClearMultiSelect,
    onSelectNode,
    onStepMoveNode,
    onIndentNode,
    onOutdentNode,
  ]);

  const startReparentPicking = useCallback(
    (sourceNodeIds: string[]) => {
      const valid = sourceNodeIds.filter((id) => Boolean(snapshot.mindMapNodes[id]));
      if (valid.length === 0) return;
      const forbidden = collectSubtreeNodeIds(snapshot.mindMapNodes, valid);
      setReparentState({
        sourceNodeIds: valid,
        forbiddenNodeIds: forbidden,
        candidateTargetNodeId: null,
      });
    },
    [snapshot.mindMapNodes]
  );

  const activateCardDragVisual = useCallback(
    (nodeId: string, pointerId: number) => {
      stopHoldTicker();
      const bar = chargeBarRefs.current[nodeId];
      if (bar) {
        bar.style.opacity = '0';
        bar.style.transform = 'scaleX(0)';
      }
      const dom = nodeDomRefs.current[nodeId];
      if (dom) {
        dom.removeAttribute('data-hold-charge');
        dom.style.transform = `translate3d(0px, 0px, 0) scale(${CARD_DRAG_LIFT_SCALE})`;
      }
      // Remove pointer from canvas pan tracking so canvas stays completely stationary during card drag
      activePointersRef.current.delete(pointerId);
      prevPointerCountRef.current = activePointersRef.current.size;
      velocitySamplesRef.current = [];
      setActiveDragNodeId(nodeId);
      if (typeof navigator !== 'undefined' && typeof navigator.vibrate === 'function') {
        try {
          navigator.vibrate(18);
        } catch {
          // Ignore unsupported vibrate calls in restricted sandboxes
        }
      }
    },
    [stopHoldTicker]
  );

  const handleCardTapSelect = useCallback(
    (nodeId: string, shiftKey: boolean) => {
      const node = snapshot.mindMapNodes[nodeId];
      if (!node) return;
      if (reparentState) {
        if (!reparentState.forbiddenNodeIds.has(nodeId)) {
          setReparentState((prev) => (prev ? { ...prev, candidateTargetNodeId: nodeId } : null));
        }
        return;
      }
      if (shiftKey || multiSelectedNodeIds.length > 0) {
        onToggleMultiSelectNode(nodeId);
        return;
      }
      onSelectNode(nodeId);
    },
    [
      snapshot.mindMapNodes,
      reparentState,
      multiSelectedNodeIds.length,
      onToggleMultiSelectNode,
      onSelectNode,
    ]
  );

  // Unified 1-finger pan + 2-finger centroid pinch + 500ms hold-to-drag card handoff + fling
  const handleCanvasPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    cancelFling();
    const target = e.target as HTMLElement;
    if (target.closest('[data-mindmap-ui="true"]') || target.closest('button')) {
      return;
    }

    e.currentTarget.setPointerCapture(e.pointerId);
    const rect = e.currentTarget.getBoundingClientRect();
    const localX = e.clientX - rect.left;
    const localY = e.clientY - rect.top;
    activePointersRef.current.set(e.pointerId, { x: localX, y: localY });

    const pts = Array.from(activePointersRef.current.values());
    prevPointerCountRef.current = pts.length;

    // 2nd finger down during card hold -> immediately cancel hold and hand off to 2-finger pinch!
    if (pts.length >= 2) {
      const holdPhase = holdMachineRef.current.phase;
      if (holdPhase.kind === 'holding') {
        stopHoldTicker();
        clearCardHoldVisual(holdPhase.nodeId);
        holdMachineRef.current.onAdditionalPointerDown();
      }
      const cx = (pts[0].x + pts[1].x) * 0.5;
      const cy = (pts[0].y + pts[1].y) * 0.5;
      prevCentroidRef.current = { x: cx, y: cy };
      prevPinchDistRef.current = Math.hypot(pts[1].x - pts[0].x, pts[1].y - pts[0].y);
      velocitySamplesRef.current = [];
      return;
    }

    // Single pointer down: arm canvas tracking AND (if on a card) arm 500ms hold-to-drag
    panMovedRef.current = false;
    prevCentroidRef.current = { x: localX, y: localY };
    prevPinchDistRef.current = null;
    velocitySamplesRef.current = [{ x: localX, y: localY, t: performance.now() }];

    const cardEl = target.closest('[data-mindmap-node="true"]') as HTMLElement | null;
    const nodeId = cardEl?.getAttribute('data-node-id');
    if (nodeId && snapshot.mindMapNodes[nodeId]) {
      const node = snapshot.mindMapNodes[nodeId];
      const isForbidden = Boolean(reparentState?.forbiddenNodeIds.has(nodeId));
      if (isForbidden) return;

      const dragAllowed = !reparentState && multiSelectedNodeIds.length === 0 && !e.shiftKey;
      holdMachineRef.current.onPrimaryDown(
        nodeId,
        e.pointerId,
        localX,
        localY,
        node.x,
        node.y,
        performance.now(),
        dragAllowed
      );
      stopHoldTicker();
      if (dragAllowed) {
        const tickHold = () => {
          const phase = holdMachineRef.current.phase;
          if (phase.kind !== 'holding') {
            holdRafRef.current = 0;
            return;
          }
          const eff = holdMachineRef.current.onTimerTick(performance.now());
          if (eff.kind === 'holdingProgress') {
            const bar = chargeBarRefs.current[eff.nodeId];
            const dom = nodeDomRefs.current[eff.nodeId];
            if (bar) {
              bar.style.opacity = eff.progress > 0 ? '0.85' : '0';
              bar.style.transform = `scaleX(${eff.progress})`;
            }
            if (dom) {
              if (eff.progress > 0) {
                dom.setAttribute('data-hold-charge', eff.progress.toFixed(2));
              } else {
                dom.removeAttribute('data-hold-charge');
              }
            }
            holdRafRef.current = window.requestAnimationFrame(tickHold);
          } else if (eff.kind === 'dragActivated') {
            activateCardDragVisual(eff.nodeId, phase.pointerId);
          }
        };
        holdRafRef.current = window.requestAnimationFrame(tickHold);
      }
    } else {
      stopHoldTicker();
      holdMachineRef.current.reset();
    }
  };

  const handleCanvasPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const rect = e.currentTarget.getBoundingClientRect();
    const localX = e.clientX - rect.left;
    const localY = e.clientY - rect.top;

    // 1. Check active card hold / drag state machine first
    const currentHoldPhase = holdMachineRef.current.phase;
    if (
      (currentHoldPhase.kind === 'holding' || currentHoldPhase.kind === 'dragging') &&
      currentHoldPhase.pointerId === e.pointerId
    ) {
      const eff = holdMachineRef.current.onPointerMove(
        e.pointerId,
        localX,
        localY,
        performance.now(),
        cameraRef.current.zoom,
        DEFAULT_CARD_DRAG_TOUCH_SLOP_PX
      );

      if (eff.kind === 'dragActivated') {
        activateCardDragVisual(eff.nodeId, e.pointerId);
        return;
      }
      if (eff.kind === 'dragMoved') {
        // Zero React setState per frame: mutate card GPU transform & incident SVG edges directly
        const dom = nodeDomRefs.current[eff.nodeId];
        if (dom) {
          dom.style.transform = `translate3d(${eff.dragWorldDx}px, ${eff.dragWorldDy}px, 0) scale(${CARD_DRAG_LIFT_SCALE})`;
        }
        syncIncidentSvgEdges(eff.nodeId, eff.dragWorldDx, eff.dragWorldDy);
        return;
      }
      if (eff.kind === 'holdingProgress') {
        // Still within touchSlop micro-jitter radius: keep canvas still and update subtle edge bar
        const bar = chargeBarRefs.current[eff.nodeId];
        if (bar) {
          bar.style.opacity = eff.progress > 0 ? '0.85' : '0';
          bar.style.transform = `scaleX(${eff.progress})`;
        }
        return;
      }
      if (eff.kind === 'handOffToCanvasPan') {
        // Moved beyond touchSlop before 500ms -> cancel card hold and fall through seamlessly to canvas pan!
        stopHoldTicker();
        clearCardHoldVisual(eff.nodeId);
      }
    }

    // 2. Canvas 1-finger pan & 2-finger centroid pinch (zero React re-renders)
    if (!activePointersRef.current.has(e.pointerId)) return;
    activePointersRef.current.set(e.pointerId, { x: localX, y: localY });

    const pts = Array.from(activePointersRef.current.values());
    const pointerCountChanged = pts.length !== prevPointerCountRef.current;
    prevPointerCountRef.current = pts.length;

    if (pts.length >= 2) {
      const cx = (pts[0].x + pts[1].x) * 0.5;
      const cy = (pts[0].y + pts[1].y) * 0.5;
      const dist = Math.hypot(pts[1].x - pts[0].x, pts[1].y - pts[0].y);
      const prevC = prevCentroidRef.current ?? { x: cx, y: cy };
      const prevD = prevPinchDistRef.current ?? dist;
      const zoomFactor = !pointerCountChanged && prevD > 8 ? dist / prevD : 1;
      const delta = safeCentroidDelta(prevC.x, prevC.y, cx, cy, pointerCountChanged);
      if (Math.abs(delta.dx) > 1 || Math.abs(delta.dy) > 1 || Math.abs(zoomFactor - 1) > 0.005) {
        panMovedRef.current = true;
      }
      cameraRef.current = applyCentroidZoomAndPan(
        cameraRef.current,
        cx,
        cy,
        zoomFactor,
        delta.dx,
        delta.dy
      );
      applyCameraToDom();
      prevCentroidRef.current = { x: cx, y: cy };
      prevPinchDistRef.current = dist;
    } else if (pts.length === 1) {
      const p = pts[0];
      const prevC = prevCentroidRef.current ?? p;
      const delta = safeCentroidDelta(prevC.x, prevC.y, p.x, p.y, pointerCountChanged);
      if (Math.abs(delta.dx) > 2 || Math.abs(delta.dy) > 2) {
        panMovedRef.current = true;
      }
      if (!pointerCountChanged) {
        cameraRef.current = {
          ...cameraRef.current,
          panX: cameraRef.current.panX + delta.dx,
          panY: cameraRef.current.panY + delta.dy,
        };
        applyCameraToDom();
        const now = performance.now();
        velocitySamplesRef.current.push({ x: p.x, y: p.y, t: now });
        if (velocitySamplesRef.current.length > 6) {
          velocitySamplesRef.current.shift();
        }
      }
      prevCentroidRef.current = { x: p.x, y: p.y };
      prevPinchDistRef.current = null;
    }
  };

  const handleCanvasPointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    const holdPhase = holdMachineRef.current.phase;
    if (
      (holdPhase.kind === 'holding' || holdPhase.kind === 'dragging') &&
      holdPhase.pointerId === e.pointerId
    ) {
      stopHoldTicker();
      const upEffect = holdMachineRef.current.onPointerUp(e.pointerId);
      clearCardHoldVisual(holdPhase.nodeId);
      if (e.currentTarget.hasPointerCapture(e.pointerId)) {
        e.currentTarget.releasePointerCapture(e.pointerId);
      }
      activePointersRef.current.delete(e.pointerId);
      prevPointerCountRef.current = activePointersRef.current.size;

      if (upEffect.kind === 'commitMove') {
        const roundedX = Math.round(upEffect.finalWorldX);
        const roundedY = Math.round(upEffect.finalWorldY);
        const origNode = snapshotRef.current.mindMapNodes[upEffect.nodeId];
        if (origNode) {
          syncIncidentSvgEdges(upEffect.nodeId, roundedX - origNode.x, roundedY - origNode.y);
        }
        setActiveDragNodeId(null);
        onMoveNode(upEffect.nodeId, roundedX, roundedY, true);
        return;
      }
      if (upEffect.kind === 'tapSelect') {
        handleCardTapSelect(upEffect.nodeId, e.shiftKey);
        return;
      }
    } else if (holdPhase.kind === 'cancelledToCanvas') {
      stopHoldTicker();
      clearCardHoldVisual(holdPhase.nodeId);
      holdMachineRef.current.onPointerUp(e.pointerId);
    }

    if (activePointersRef.current.has(e.pointerId)) {
      activePointersRef.current.delete(e.pointerId);
      if (e.currentTarget.hasPointerCapture(e.pointerId)) {
        e.currentTarget.releasePointerCapture(e.pointerId);
      }
      const remaining = Array.from(activePointersRef.current.values());
      prevPointerCountRef.current = remaining.length;

      if (remaining.length === 1) {
        // Smooth 2->1 finger handoff: reset centroid anchor to prevent jump
        prevCentroidRef.current = { x: remaining[0].x, y: remaining[0].y };
        prevPinchDistRef.current = null;
        velocitySamplesRef.current = [];
      } else if (remaining.length === 0) {
        if (!panMovedRef.current) {
          if (reparentState?.candidateTargetNodeId) {
            setReparentState((prev) => (prev ? { ...prev, candidateTargetNodeId: null } : null));
          } else if (!reparentState) {
            onSelectNode(null);
          }
        } else {
          // Compute release velocity for inertial fling
          const samples = velocitySamplesRef.current;
          if (samples.length >= 2) {
            const first = samples[0];
            const last = samples[samples.length - 1];
            const dt = (last.t - first.t) / 1000;
            if (dt > 0.008 && dt < 0.25) {
              const vx = (last.x - first.x) / dt;
              const vy = (last.y - first.y) / dt;
              if (Math.hypot(vx, vy) > 120) {
                startInertialFling(vx, vy);
              }
            }
          }
        }
        prevCentroidRef.current = null;
        prevPinchDistRef.current = null;
        velocitySamplesRef.current = [];
      }
    }
  };

  const handleCanvasPointerCancel = (e: React.PointerEvent<HTMLDivElement>) => {
    stopHoldTicker();
    const cancelEffect = holdMachineRef.current.onPointerCancel();
    if (cancelEffect.kind === 'rollback') {
      clearCardHoldVisual(cancelEffect.nodeId);
      syncIncidentSvgEdges(cancelEffect.nodeId, 0, 0);
      setActiveDragNodeId(null);
    } else {
      clearCardHoldVisual();
    }
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId);
    }
    activePointersRef.current.delete(e.pointerId);
    prevPointerCountRef.current = activePointersRef.current.size;
    if (activePointersRef.current.size === 0) {
      prevCentroidRef.current = null;
      prevPinchDistRef.current = null;
      velocitySamplesRef.current = [];
    }
  };

  const handleWheel = (e: React.WheelEvent<HTMLDivElement>) => {
    cancelFling();
    const el = containerRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const pointerX = e.clientX - rect.left;
    const pointerY = e.clientY - rect.top;
    const factor = e.deltaY < 0 ? 1.1 : 0.91;
    cameraRef.current = applyCentroidZoomAndPan(
      cameraRef.current,
      pointerX,
      pointerY,
      factor,
      0,
      0
    );
    applyCameraToDom();
  };

  const nodeByCardId = useMemo(() => {
    const map: Record<string, MindMapNode> = {};
    for (const n of visibleNodes) {
      map[n.cardId] = n;
    }
    return map;
  }, [visibleNodes]);
  nodeByCardIdRef.current = nodeByCardId;

  const selectedNode = selectedNodeId ? snapshot.mindMapNodes[selectedNodeId] : null;
  const selectedCard = selectedNode ? snapshot.cards[selectedNode.cardId] : null;
  const multiSelectedSet = useMemo(() => new Set(multiSelectedNodeIds), [multiSelectedNodeIds]);

  // Compute viewport-clamped popover coordinates for candidate target node B
  const reparentPopoverLayout = useMemo(() => {
    if (!reparentState?.candidateTargetNodeId || !containerRef.current) return null;
    const targetNode = snapshot.mindMapNodes[reparentState.candidateTargetNodeId];
    if (!targetNode) return null;
    const rect = containerRef.current.getBoundingClientRect();
    const sz = nodeSizes[targetNode.id] ?? { width: 240, height: 96 };
    const screenPt = worldToScreen(
      targetNode.x + sz.width * 0.5,
      targetNode.y,
      cameraRef.current
    );
    const popW = 264;
    const popH = 152;
    const margin = 12;
    const left = Math.max(margin, Math.min(rect.width - popW - margin, screenPt.x - popW * 0.5));
    const preferredTop = screenPt.y - popH - margin;
    const top =
      preferredTop < 64
        ? Math.min(rect.height - popH - 72, Math.max(64, screenPt.y + 32))
        : preferredTop;
    const targetCard = snapshot.cards[targetNode.cardId];
    return {
      node: targetNode,
      label: targetCard ? cardDisplayLabel(targetCard) : targetNode.id,
      left,
      top,
    };
  }, [reparentState, snapshot.mindMapNodes, snapshot.cards, nodeSizes]);

  return (
    <section
      aria-label="脑图森林画布"
      className="relative flex h-full flex-col bg-[#16171A] overflow-hidden"
    >
      {/* Hoist Focus Banner */}
      {hoistRootId && snapshot.mindMapNodes[hoistRootId] && (
        <div className="z-20 flex items-center justify-between border-b border-[#0A84FF]/30 bg-[#0A84FF]/10 px-4 py-1.5 text-xs text-[#DCEBFF]">
          <span>分支专注模式：仅显示当前子树</span>
          <button
            type="button"
            onClick={() => onToggleHoist(null)}
            className="font-medium text-[#60A5FA] hover:underline"
          >
            退出专注
          </button>
        </div>
      )}

      {/* Infinite 60/120FPS GPU-Transformed Dot-Grid Canvas */}
      <div
        ref={containerRef}
        data-testid="mindmap-canvas"
        onPointerDown={handleCanvasPointerDown}
        onPointerMove={handleCanvasPointerMove}
        onPointerUp={handleCanvasPointerUp}
        onPointerCancel={handleCanvasPointerCancel}
        onWheel={handleWheel}
        className="relative flex-1 overflow-hidden touch-none cursor-grab active:cursor-grabbing"
        style={{
          backgroundImage: 'radial-gradient(rgba(255,255,255,0.11) 1px, transparent 1px)',
          backgroundSize: '26px 26px',
          backgroundPosition: '32px 36px',
        }}
      >
        {/* Top Non-Blocking ReparentPicking Guide Banner */}
        {reparentState && (
          <div
            data-mindmap-ui="true"
            data-testid="reparent-banner"
            onPointerDown={(e) => e.stopPropagation()}
            className="absolute top-3 left-1/2 z-30 flex -translate-x-1/2 items-center gap-2 rounded-2xl border border-[#0A84FF]/60 bg-[#25282E]/95 backdrop-blur-md px-3.5 py-2 shadow-2xl max-w-[94%]"
          >
            <GitFork className="h-4 w-4 shrink-0 text-[#0A84FF]" />
            <span className="text-xs font-medium text-[#ECEEF2] whitespace-nowrap">
              {reparentState.sourceNodeIds.length > 1
                ? `点选目标节点以批量重挂 ${reparentState.sourceNodeIds.length} 张卡片`
                : '请点选合法目标节点（画布仍可自由平移缩放）'}
            </span>
            <button
              type="button"
              onClick={() => {
                onCommitReparent(reparentState.sourceNodeIds, null, 'root');
                setReparentState(null);
              }}
              className="inline-flex min-h-[36px] items-center rounded-xl border border-white/15 bg-[#1D1F23] px-2.5 text-xs font-medium text-[#ECEEF2] hover:bg-white/10 whitespace-nowrap"
            >
              设为独立根节点
            </button>
            <button
              type="button"
              onClick={() => setReparentState(null)}
              className="inline-flex min-h-[36px] items-center rounded-xl px-2.5 text-xs font-medium text-[#9CA3AF] hover:bg-white/10 hover:text-white whitespace-nowrap"
            >
              取消
            </button>
          </div>
        )}

        {/* GPU World Transform Layer */}
        <div
          ref={worldLayerRef}
          className="absolute left-0 top-0 origin-top-left will-change-transform"
          style={{
            transform: 'translate3d(32px, 36px, 0) scale(0.92)',
          }}
        >
          {/* SVG Edges Layer */}
          <svg
            className="pointer-events-none overflow-visible"
            width="1"
            height="1"
            style={{ position: 'absolute', left: 0, top: 0 }}
          >
            {visibleNodes.map((node) => {
              if (!node.parentId || !visibleIds.has(node.parentId)) return null;
              const parent = snapshot.mindMapNodes[node.parentId];
              if (!parent) return null;
              const pSize = nodeSizes[parent.id] ?? { width: 240, height: 96 };
              const cSize = nodeSizes[node.id] ?? { width: 240, height: 96 };
              const cubic = computeTreeEdgeWorldCubic(
                { x: parent.x, y: parent.y },
                pSize.width,
                pSize.height,
                { x: node.x, y: node.y },
                cSize.height
              );
              return (
                <path
                  key={`edge-${parent.id}-${node.id}`}
                  ref={(el) => {
                    treeEdgePathRefs.current[node.id] = el;
                  }}
                  data-edge-parent={parent.id}
                  data-edge-child={node.id}
                  d={`M ${cubic.startX} ${cubic.startY} C ${cubic.ctrl1X} ${cubic.ctrl1Y}, ${cubic.ctrl2X} ${cubic.ctrl2Y}, ${cubic.endX} ${cubic.endY}`}
                  fill="none"
                  stroke="#70809A"
                  strokeWidth={2}
                  strokeLinecap="round"
                />
              );
            })}

            {showBacklinks &&
              Object.values(snapshot.cardLinks).map((link) => {
                const srcNode = nodeByCardId[link.sourceId];
                const dstNode = nodeByCardId[link.targetId];
                if (!srcNode || !dstNode) return null;
                const sSize = nodeSizes[srcNode.id] ?? { width: 240, height: 96 };
                const dSize = nodeSizes[dstNode.id] ?? { width: 240, height: 96 };
                const quad = computeBacklinkWorldQuad(
                  { x: srcNode.x, y: srcNode.y },
                  sSize.width,
                  sSize.height,
                  { x: dstNode.x, y: dstNode.y },
                  dSize.width,
                  dSize.height
                );
                return (
                  <g key={link.id}>
                    <path
                      ref={(el) => {
                        backlinkPathRefs.current[link.id] = el;
                      }}
                      data-backlink-id={link.id}
                      d={`M ${quad.startX} ${quad.startY} Q ${quad.ctrlX} ${quad.ctrlY} ${quad.endX} ${quad.endY}`}
                      fill="none"
                      stroke="#0A84FF"
                      strokeOpacity={0.72}
                      strokeWidth={1.75}
                      strokeDasharray="6 5"
                    />
                    {link.label && (
                      <text
                        ref={(el) => {
                          backlinkLabelRefs.current[link.id] = el;
                        }}
                        x={quad.ctrlX}
                        y={quad.ctrlY + 26}
                        textAnchor="middle"
                        fontSize="11"
                        fill="#93C5FD"
                        className="select-none"
                      >
                        {link.label}
                      </text>
                    )}
                  </g>
                );
              })}
          </svg>

          {/* MindMap Cards */}
          {visibleNodes.map((node) => {
            const card = snapshot.cards[node.cardId];
            if (!card) return null;
            const customTitle = cardCustomTitleTrimmed(card);
            const resolvableAnchorIds = cardAllAnchorIds(card).filter((aid) => {
              const anc = snapshot.anchors[aid];
              return Boolean(anc && snapshot.documents[anc.docId]);
            });
            const primaryAnchor = cardResolvableSourceAnchor(snapshot, card);
            const isRegion = primaryAnchor?.payload.kind === 'Region';
            const colorMeta = card.color ? ANNOTATION_COLORS[card.color] : null;
            const isMultiSelected = multiSelectedSet.has(node.id);
            const isCandidateTarget = reparentState?.candidateTargetNodeId === node.id;
            const isForbiddenReparent = Boolean(reparentState?.forbiddenNodeIds.has(node.id));
            const isDraggingThisCard = activeDragNodeId === node.id;
            const isSelected =
              node.id === selectedNodeId ||
              isMultiSelected ||
              isCandidateTarget ||
              isDraggingThisCard;
            const isPulsing = node.id === pulseNodeId;
            const childIds = forest.childrenByParent[node.id] ?? [];
            const outCount = (linkIndex.outgoing[card.id] ?? []).length;
            const inCount = (linkIndex.incoming[card.id] ?? []).length;
            const linkCount = outCount + inCount;
            const sz = nodeSizes[node.id] ?? { width: 240, height: 96 };

            const tagAlpha = nodeFilterAlpha(card, selectedTagFilter);
            const effectiveOpacity = isForbiddenReparent ? Math.min(tagAlpha, 0.25) : tagAlpha;

            return (
              <div
                key={node.id}
                ref={(el) => {
                  nodeDomRefs.current[node.id] = el;
                }}
                data-mindmap-node="true"
                data-node-id={node.id}
                data-parent-id={node.parentId ?? ''}
                data-order-index={node.orderIndex}
                data-tag-dimmed={tagAlpha < 1 ? 'true' : 'false'}
                data-reparent-forbidden={isForbiddenReparent ? 'true' : 'false'}
                data-drag-active={isDraggingThisCard ? 'true' : 'false'}
                data-testid={`mindmap-node-${card.seqNo}`}
                style={{
                  left: `${node.x}px`,
                  top: `${node.y}px`,
                  width: `${sz.width}px`,
                  opacity: effectiveOpacity,
                  borderColor:
                    isDraggingThisCard || isSelected
                      ? '#0A84FF'
                      : colorMeta
                      ? colorMeta.borderRgba
                      : 'rgba(255,255,255,0.14)',
                }}
                className={`absolute rounded-xl bg-[#25282E] border transition-[box-shadow,opacity] select-none will-change-transform ${
                  isForbiddenReparent
                    ? 'cursor-not-allowed'
                    : isDraggingThisCard
                    ? 'cursor-grabbing z-40 ring-2 ring-[#0A84FF] shadow-[0_18px_40px_rgba(0,0,0,0.65),0_0_0_2px_rgba(10,132,255,0.55)]'
                    : reparentState
                    ? 'cursor-pointer ring-1 ring-[#0A84FF]/40'
                    : ''
                } ${
                  isSelected && !isDraggingThisCard
                    ? 'shadow-[0_0_0_2px_rgba(10,132,255,0.45),0_10px_28px_rgba(0,0,0,0.45)] z-20'
                    : !isDraggingThisCard
                    ? 'shadow-[0_4px_14px_rgba(0,0,0,0.32)] hover:bg-[#292D34] z-10'
                    : ''
                } ${isPulsing ? 'animate-anchor-pulse' : ''}`}
              >
                {/* Minimalist low-saturation 200ms..500ms hold charge bar (zero React rerenders) */}
                <div
                  aria-hidden="true"
                  className="pointer-events-none absolute top-[2px] left-2 right-2 h-[2.5px] overflow-hidden rounded-full"
                >
                  <div
                    ref={(el) => {
                      chargeBarRefs.current[node.id] = el;
                    }}
                    data-hold-progress-bar={node.id}
                    className="h-full w-full origin-left rounded-full bg-[#60A5FA]/70"
                    style={{ opacity: 0, transform: 'scaleX(0)' }}
                  />
                </div>
                <div className="p-3 space-y-2">
                  {customTitle && (
                    <div className="flex items-center justify-between gap-2">
                      <h3 className="text-[13px] font-semibold text-[#ECEEF2] truncate">
                        {customTitle}
                      </h3>
                      {colorMeta && (
                        <span
                          className="h-2.5 w-2.5 rounded-full shrink-0"
                          style={{ backgroundColor: colorMeta.hex }}
                          aria-label={colorMeta.nameZh}
                        />
                      )}
                    </div>
                  )}

                  {isRegion && primaryAnchor && primaryAnchor.payload.kind === 'Region' ? (
                    <RegionCropPreview
                      anchor={primaryAnchor}
                      document={snapshot.documents[primaryAnchor.docId]}
                      liveNormRect={liveRegionOverrides[primaryAnchor.id]}
                      maxHeight={184}
                      fallbackWidth={212}
                    />
                  ) : card.detachedImageDataUrl ? (
                    <div className="relative overflow-hidden rounded-lg border border-white/[0.1] bg-[#16171A]">
                      <img
                        src={card.detachedImageDataUrl}
                        alt={card.detachedImageLabel ?? '已保留的截图摘录'}
                        className="block w-full h-auto object-contain bg-white"
                        style={{ maxHeight: 148 }}
                        draggable={false}
                      />
                    </div>
                  ) : null}

                  {card.excerptText && (
                    <p className="text-[12.5px] leading-[1.52] text-[#D7DCE4] line-clamp-4">
                      {card.excerptText}
                    </p>
                  )}

                  {showNotes && card.noteMarkdown.trim().length > 0 && (
                    <div className="rounded-lg bg-[#1D1F23] px-2.5 py-2 border border-white/[0.06]">
                      <MarkdownRenderer markdown={card.noteMarkdown} compact />
                    </div>
                  )}

                  <div className="flex items-center justify-between pt-0.5 text-[11px] text-[#8E96A4]">
                    <div className="flex items-center gap-1.5 font-mono-tabular">
                      <span>{cardSeqLabel(card)}</span>
                      {primaryAnchor ? (
                        <>
                          <span aria-hidden="true">·</span>
                          <span>P{primaryAnchor.pageIdx + 1}</span>
                        </>
                      ) : (
                        <>
                          <span aria-hidden="true">·</span>
                          <span className="text-[#6B7280]">无原文回溯</span>
                        </>
                      )}
                      {resolvableAnchorIds.length > 1 && (
                        <>
                          <span aria-hidden="true">·</span>
                          <span>{resolvableAnchorIds.length} 锚点</span>
                        </>
                      )}
                      {linkCount > 0 && (
                        <>
                          <span aria-hidden="true">·</span>
                          <span className="inline-flex items-center gap-0.5 text-[#93C5FD]">
                            <Link2 className="h-3 w-3" />
                            {linkCount}
                          </span>
                        </>
                      )}
                    </div>

                    <div className="flex items-center gap-1">
                      {primaryAnchor && !reparentState && (
                        <button
                          type="button"
                          aria-label={`回溯原文 ${cardSeqLabel(card)}`}
                          onPointerDown={(e) => e.stopPropagation()}
                          onClick={(e) => {
                            e.stopPropagation();
                            onJumpToSource(card.id);
                          }}
                          className="inline-flex items-center gap-1 rounded-md px-1.5 py-1 text-[11px] font-medium text-[#93C5FD] bg-[#0A84FF]/10 hover:bg-[#0A84FF]/25 hover:text-white transition-colors"
                        >
                          <BookOpen className="h-3 w-3" />
                          <span>回溯</span>
                        </button>
                      )}
                      {!reparentState && (
                        <button
                          type="button"
                          aria-label={`编辑卡片 ${cardSeqLabel(card)}`}
                          onPointerDown={(e) => e.stopPropagation()}
                          onClick={(e) => {
                            e.stopPropagation();
                            onSelectNode(node.id);
                            onInspectCard(card.id);
                          }}
                          className="rounded p-1 text-[#9CA3AF] hover:bg-white/10 hover:text-[#ECEEF2]"
                        >
                          <Edit3 className="h-3.5 w-3.5" />
                        </button>
                      )}
                      {childIds.length > 0 && (
                        <button
                          type="button"
                          aria-label={
                            node.collapsed
                              ? `展开子节点 ${cardSeqLabel(card)}`
                              : `折叠子节点 ${cardSeqLabel(card)}`
                          }
                          onPointerDown={(e) => e.stopPropagation()}
                          onClick={(e) => {
                            e.stopPropagation();
                            onToggleCollapse(node.id);
                          }}
                          className="inline-flex items-center gap-0.5 rounded px-1 py-0.5 text-[10px] font-mono-tabular text-[#9CA3AF] hover:bg-white/10 hover:text-[#ECEEF2]"
                        >
                          {node.collapsed ? (
                            <>
                              <ChevronRight className="h-3 w-3" />
                              <span>{childIds.length}</span>
                            </>
                          ) : (
                            <ChevronDown className="h-3 w-3" />
                          )}
                        </button>
                      )}
                    </div>
                  </div>
                </div>
              </div>
            );
          })}
        </div>

        {/* Viewport-Clamped 3-Way Reparent Placement Popover */}
        {reparentState && reparentPopoverLayout && (
          <div
            data-mindmap-ui="true"
            data-testid="reparent-popover"
            onPointerDown={(e) => e.stopPropagation()}
            style={{
              left: `${reparentPopoverLayout.left}px`,
              top: `${reparentPopoverLayout.top}px`,
              width: '264px',
            }}
            className="absolute z-40 rounded-2xl border border-[#0A84FF]/70 bg-[#25282E] p-3 shadow-2xl space-y-2"
          >
            <div className="flex items-center justify-between gap-2">
              <span className="truncate text-xs font-semibold text-[#ECEEF2]">
                挂载至 {reparentPopoverLayout.label}
              </span>
              <button
                type="button"
                aria-label="关闭挂载选项"
                onClick={() =>
                  setReparentState((prev) => (prev ? { ...prev, candidateTargetNodeId: null } : null))
                }
                className="rounded p-0.5 text-[#9CA3AF] hover:text-white"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>
            <button
              type="button"
              onClick={() => {
                onCommitReparent(
                  reparentState.sourceNodeIds,
                  reparentPopoverLayout.node.id,
                  'asChild'
                );
                setReparentState(null);
              }}
              className="w-full min-h-[44px] rounded-xl bg-[#0A84FF] text-xs font-medium text-white hover:bg-[#0070E0]"
            >
              作为子节点
            </button>
            <div className="grid grid-cols-2 gap-2">
              <button
                type="button"
                onClick={() => {
                  onCommitReparent(
                    reparentState.sourceNodeIds,
                    reparentPopoverLayout.node.id,
                    'insertBefore'
                  );
                  setReparentState(null);
                }}
                className="min-h-[44px] rounded-xl border border-white/15 bg-[#1D1F23] text-xs font-medium text-[#ECEEF2] hover:bg-white/10"
              >
                插在其前
              </button>
              <button
                type="button"
                onClick={() => {
                  onCommitReparent(
                    reparentState.sourceNodeIds,
                    reparentPopoverLayout.node.id,
                    'insertAfter'
                  );
                  setReparentState(null);
                }}
                className="min-h-[44px] rounded-xl border border-white/15 bg-[#1D1F23] text-xs font-medium text-[#ECEEF2] hover:bg-white/10"
              >
                插在其后
              </button>
            </div>
          </div>
        )}

        {/* Bottom Safe-Area Control Stack: Multi-Select OR Single-Step Adjust + Floating Capsule */}
        <div
          data-mindmap-ui="true"
          onPointerDown={(e) => e.stopPropagation()}
          className="pointer-events-none absolute bottom-3 left-1/2 z-30 flex -translate-x-1/2 flex-col items-center gap-2 max-w-[96%]"
        >
          {/* Multi-Select Batch Toolbar */}
          {multiSelectedNodeIds.length > 0 && !reparentState && (
            <div
              data-testid="multiselect-batch-bar"
              className="pointer-events-auto flex items-center gap-1 rounded-2xl border border-[#0A84FF]/60 bg-[#25282E]/95 backdrop-blur-md px-2.5 py-1.5 shadow-2xl overflow-x-auto max-w-full"
            >
              <span className="px-2 text-xs font-semibold text-[#93C5FD] whitespace-nowrap">
                已选 {multiSelectedNodeIds.length} 项
              </span>
              <button
                type="button"
                onClick={() => onGroupNodes(multiSelectedNodeIds)}
                className="inline-flex min-h-[44px] items-center gap-1.5 rounded-xl bg-[#0A84FF] px-3 text-xs font-medium text-white hover:bg-[#0070E0] whitespace-nowrap"
              >
                <Layers className="h-3.5 w-3.5" />
                <span>成组</span>
              </button>
              <button
                type="button"
                onClick={() => startReparentPicking(multiSelectedNodeIds)}
                className="inline-flex min-h-[44px] items-center gap-1.5 rounded-xl px-2.5 text-xs font-medium text-[#ECEEF2] hover:bg-white/10 whitespace-nowrap"
              >
                <GitFork className="h-3.5 w-3.5" />
                <span>批量重挂</span>
              </button>
              <button
                type="button"
                onClick={() => onBatchDetachNodes(multiSelectedNodeIds)}
                className="inline-flex min-h-[44px] items-center gap-1.5 rounded-xl px-2.5 text-xs font-medium text-[#ECEEF2] hover:bg-white/10 whitespace-nowrap"
              >
                <Split className="h-3.5 w-3.5" />
                <span>批量脱离</span>
              </button>
              <button
                type="button"
                onClick={onClearMultiSelect}
                className="inline-flex min-h-[44px] items-center gap-1 rounded-xl px-2.5 text-xs font-medium text-[#9CA3AF] hover:bg-white/10 hover:text-white whitespace-nowrap"
              >
                <X className="h-3.5 w-3.5" />
                <span>取消</span>
              </button>
            </div>
          )}

          {/* Single-Step Local Hierarchy Adjust Bar (>= 48px touch height) */}
          {selectedNode && selectedCard && multiSelectedNodeIds.length === 0 && !reparentState && (
            <div
              data-testid="node-adjust-bar"
              className="pointer-events-auto flex items-center gap-1 rounded-2xl border border-white/15 bg-[#25282E]/95 backdrop-blur-md px-2 py-1 shadow-xl overflow-x-auto max-w-full"
            >
              <button
                type="button"
                disabled={!canMoveUp(snapshot, selectedNode.id)}
                onClick={() => onStepMoveNode(selectedNode.id, -1)}
                className="inline-flex min-h-[48px] min-w-[48px] items-center justify-center gap-1 rounded-xl px-2.5 text-xs font-medium text-[#ECEEF2] hover:bg-white/10 disabled:opacity-35 whitespace-nowrap"
              >
                <ArrowUp className="h-3.5 w-3.5" />
                <span>上移</span>
              </button>
              <button
                type="button"
                disabled={!canMoveDown(snapshot, selectedNode.id)}
                onClick={() => onStepMoveNode(selectedNode.id, 1)}
                className="inline-flex min-h-[48px] min-w-[48px] items-center justify-center gap-1 rounded-xl px-2.5 text-xs font-medium text-[#ECEEF2] hover:bg-white/10 disabled:opacity-35 whitespace-nowrap"
              >
                <ArrowDown className="h-3.5 w-3.5" />
                <span>下移</span>
              </button>
              <button
                type="button"
                disabled={!canIndent(snapshot, selectedNode.id)}
                onClick={() => onIndentNode(selectedNode.id)}
                className="inline-flex min-h-[48px] min-w-[48px] items-center justify-center gap-1 rounded-xl px-2.5 text-xs font-medium text-[#ECEEF2] hover:bg-white/10 disabled:opacity-35 whitespace-nowrap"
              >
                <ArrowRight className="h-3.5 w-3.5" />
                <span>降级</span>
              </button>
              <button
                type="button"
                disabled={!canOutdent(snapshot, selectedNode.id)}
                onClick={() => onOutdentNode(selectedNode.id)}
                className="inline-flex min-h-[48px] min-w-[48px] items-center justify-center gap-1 rounded-xl px-2.5 text-xs font-medium text-[#ECEEF2] hover:bg-white/10 disabled:opacity-35 whitespace-nowrap"
              >
                <ArrowLeft className="h-3.5 w-3.5" />
                <span>升级</span>
              </button>
              <button
                type="button"
                disabled={!canDetach(snapshot, selectedNode.id)}
                onClick={() => onDetachNode(selectedNode.id)}
                className="inline-flex min-h-[48px] min-w-[48px] items-center justify-center gap-1 rounded-xl px-2.5 text-xs font-medium text-[#ECEEF2] hover:bg-white/10 disabled:opacity-35 whitespace-nowrap"
              >
                <Split className="h-3.5 w-3.5" />
                <span>脱离</span>
              </button>
              <button
                type="button"
                onClick={() => startReparentPicking([selectedNode.id])}
                className="inline-flex min-h-[48px] min-w-[48px] items-center justify-center gap-1 rounded-xl bg-[#0A84FF]/20 px-3 text-xs font-semibold text-[#60A5FA] hover:bg-[#0A84FF]/30 whitespace-nowrap"
              >
                <GitFork className="h-3.5 w-3.5" />
                <span>重挂</span>
              </button>
              <button
                type="button"
                aria-label="进入多选模式"
                onClick={() => onToggleMultiSelectNode(selectedNode.id)}
                className="inline-flex min-h-[48px] items-center justify-center gap-1 rounded-xl px-2.5 text-xs font-medium text-[#9CA3AF] hover:bg-white/10 hover:text-[#ECEEF2] whitespace-nowrap"
              >
                <CheckSquare className="h-3.5 w-3.5" />
                <span>多选</span>
              </button>
              <button
                type="button"
                onClick={() => onAddChildNode(selectedNode.id)}
                className="inline-flex min-h-[48px] items-center justify-center gap-1 rounded-xl px-2.5 text-xs font-medium text-[#ECEEF2] hover:bg-white/10 whitespace-nowrap"
              >
                <Plus className="h-3.5 w-3.5" />
                <span>子节点</span>
              </button>
            </div>
          )}

          {/* Bottom Safe-Area Floating Control Capsule (1:1 Rust Desktop) */}
          <div
            data-testid="mindmap-floating-controls"
            className="pointer-events-auto relative flex items-center gap-0.5 rounded-2xl border border-white/12 bg-[#1D1F23]/92 backdrop-blur-md px-1.5 py-1 shadow-xl max-w-full"
          >
            <button
              type="button"
              aria-label="居中适图"
              onClick={fitView}
              className="inline-flex min-h-[36px] items-center gap-1 rounded-xl px-2 text-[11px] font-medium text-[#ECEEF2] hover:bg-white/10 whitespace-nowrap shrink-0"
            >
              <Maximize2 className="h-3.5 w-3.5" />
              <span>适图</span>
            </button>
            <button
              type="button"
              data-testid="mindmap-zoom-reset"
              title="点击重置 100%"
              onClick={resetZoom100}
              className="inline-flex min-h-[36px] min-w-[46px] items-center justify-center rounded-xl bg-[#25282E] px-1.5 text-[11px] font-mono-tabular font-medium text-[#ECEEF2] hover:bg-[#2E323A] whitespace-nowrap shrink-0"
            >
              <span ref={zoomTextRef}>92%</span>
            </button>
            <button
              type="button"
              aria-label="自动排版"
              onClick={onAutoTidyLayout}
              className="inline-flex min-h-[36px] items-center gap-1 rounded-xl px-2 text-[11px] font-medium text-[#ECEEF2] hover:bg-white/10 whitespace-nowrap shrink-0"
            >
              <LayoutGrid className="h-3.5 w-3.5 text-[#0A84FF]" />
              <span>排版</span>
            </button>
            <button
              type="button"
              aria-pressed={showNotes}
              onClick={onToggleNotes}
              className={`inline-flex min-h-[36px] items-center gap-1 rounded-xl px-2 text-[11px] font-medium whitespace-nowrap shrink-0 ${
                showNotes ? 'bg-[#0A84FF]/18 text-[#93C5FD]' : 'text-[#9CA3AF] hover:bg-white/10'
              }`}
            >
              {showNotes ? <Eye className="h-3.5 w-3.5" /> : <EyeOff className="h-3.5 w-3.5" />}
              <span>批注</span>
            </button>
            <button
              type="button"
              aria-pressed={showBacklinks}
              onClick={onToggleBacklinks}
              className={`inline-flex min-h-[36px] items-center gap-1 rounded-xl px-2 text-[11px] font-medium whitespace-nowrap shrink-0 ${
                showBacklinks
                  ? 'bg-[#0A84FF]/18 text-[#93C5FD]'
                  : 'text-[#9CA3AF] hover:bg-white/10'
              }`}
            >
              <GitBranch className="h-3.5 w-3.5" />
              <span>双链</span>
            </button>
            <button
              type="button"
              aria-label="标签筛选"
              aria-expanded={tagMenuOpen}
              onClick={() => setTagMenuOpen((v) => !v)}
              className={`inline-flex min-h-[36px] items-center gap-1 rounded-xl px-2 text-[11px] font-medium whitespace-nowrap shrink-0 ${
                selectedTagFilter
                  ? 'bg-[#0A84FF] text-white'
                  : 'text-[#ECEEF2] hover:bg-white/10'
              }`}
            >
              <Tag className="h-3.5 w-3.5" />
              <span>{selectedTagFilter ? `#${selectedTagFilter}` : '标签'}</span>
            </button>
            <button
              type="button"
              aria-label="新建脑图卡片"
              onClick={() => onAddChildNode(selectedNodeId)}
              className="inline-flex min-h-[36px] items-center gap-1 rounded-xl bg-[#0A84FF] px-2 text-[11px] font-medium text-white hover:bg-[#0070E0] whitespace-nowrap shrink-0"
            >
              <Plus className="h-3.5 w-3.5" />
              <span>新卡片</span>
            </button>
          </div>

          {/* Tag Filter Dropdown anchored above floating capsule */}
          {tagMenuOpen && (
            <div
              data-testid="tag-filter-menu"
              className="pointer-events-auto absolute bottom-12 right-0 z-40 min-w-[160px] rounded-xl border border-white/15 bg-[#25282E] p-1.5 shadow-2xl space-y-1"
            >
              <button
                type="button"
                onClick={() => {
                  onSelectTagFilter(null);
                  setTagMenuOpen(false);
                }}
                className={`w-full rounded-lg px-2.5 py-1.5 text-left text-xs ${
                  selectedTagFilter === null
                    ? 'bg-[#0A84FF]/20 text-[#ECEEF2] font-medium'
                    : 'text-[#9CA3AF] hover:bg-white/10'
                }`}
              >
                全部显示
              </button>
              {availableTags.map((tag) => (
                <button
                  key={tag}
                  type="button"
                  onClick={() => {
                    onSelectTagFilter(selectedTagFilter === tag ? null : tag);
                    setTagMenuOpen(false);
                  }}
                  className={`w-full rounded-lg px-2.5 py-1.5 text-left text-xs ${
                    selectedTagFilter === tag
                      ? 'bg-[#0A84FF] text-white font-medium'
                      : 'text-[#ECEEF2] hover:bg-white/10'
                  }`}
                >
                  #{tag}
                </button>
              ))}
            </div>
          )}
        </div>
      </div>
    </section>
  );
};
