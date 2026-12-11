//! Core domain entities and normalized page-space geometry types.

use serde::{Deserialize, Serialize};

use crate::command::CoreError;
use crate::id::{AnchorId, CardId, DocumentId, LinkId, MindMapNodeId};

const COORD_EPS: f32 = 1.0e-5;

fn normalize_unit_coord(value: f32, axis: &str) -> Result<f32, CoreError> {
    if !value.is_finite() {
        return Err(CoreError::InvalidNormalizedCoord(format!(
            "{axis} must be finite, got {value}"
        )));
    }
    if (-COORD_EPS..=0.0).contains(&value) {
        return Ok(0.0);
    }
    if (1.0..=1.0 + COORD_EPS).contains(&value) {
        return Ok(1.0);
    }
    if (0.0..=1.0).contains(&value) {
        return Ok(value);
    }
    Err(CoreError::InvalidNormalizedCoord(format!(
        "{axis} must be within [0.0, 1.0], got {value}"
    )))
}

/// A 2D point in normalized page coordinates `[0.0, 1.0] x [0.0, 1.0]`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NormPoint {
    pub x: f32,
    pub y: f32,
}

impl NormPoint {
    /// Creates a validated normalized point, clamping minor floating-point epsilon overshoot.
    pub fn new(x: f32, y: f32) -> Result<Self, CoreError> {
        Ok(Self {
            x: normalize_unit_coord(x, "x")?,
            y: normalize_unit_coord(y, "y")?,
        })
    }
}

/// An axis-aligned rectangle in normalized page coordinates `[0.0, 1.0] x [0.0, 1.0]`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NormRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl NormRect {
    /// Creates a validated normalized rectangle with strictly positive dimensions inside `[0.0, 1.0]`.
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Result<Self, CoreError> {
        if !x.is_finite() || !y.is_finite() || !width.is_finite() || !height.is_finite() {
            return Err(CoreError::InvalidNormalizedCoord(
                "rectangle coordinates and dimensions must be finite".to_string(),
            ));
        }
        if x < -COORD_EPS || y < -COORD_EPS {
            return Err(CoreError::InvalidNormalizedCoord(format!(
                "rectangle origin ({x}, {y}) must be >= 0.0"
            )));
        }
        if x > 1.0 + COORD_EPS || y > 1.0 + COORD_EPS {
            return Err(CoreError::InvalidNormalizedCoord(format!(
                "rectangle origin ({x}, {y}) must be <= 1.0"
            )));
        }
        if width <= 0.0 || height <= 0.0 {
            return Err(CoreError::InvalidNormalizedCoord(format!(
                "rectangle dimensions ({width} x {height}) must be > 0.0"
            )));
        }
        let right = x + width;
        let bottom = y + height;
        if right > 1.0 + COORD_EPS || bottom > 1.0 + COORD_EPS {
            return Err(CoreError::InvalidNormalizedCoord(format!(
                "rectangle extent ({right}, {bottom}) exceeds 1.0"
            )));
        }

        let nx = if x <= 0.0 { 0.0 } else { x.min(1.0) };
        let ny = if y <= 0.0 { 0.0 } else { y.min(1.0) };
        let nwidth = if nx + width > 1.0 { 1.0 - nx } else { width };
        let nheight = if ny + height > 1.0 { 1.0 - ny } else { height };

        if nwidth <= 0.0 || nheight <= 0.0 {
            return Err(CoreError::InvalidNormalizedCoord(
                "rectangle has zero area after normalization".to_string(),
            ));
        }

        Ok(Self {
            x: nx,
            y: ny,
            width: nwidth,
            height: nheight,
        })
    }

    /// Constructs a normalized rectangle from two opposite corner points, rejecting zero-area rects.
    pub fn from_corners(a: NormPoint, b: NormPoint) -> Result<Self, CoreError> {
        let a = NormPoint::new(a.x, a.y)?;
        let b = NormPoint::new(b.x, b.y)?;
        let min_x = a.x.min(b.x);
        let max_x = a.x.max(b.x);
        let min_y = a.y.min(b.y);
        let max_y = a.y.max(b.y);
        let width = max_x - min_x;
        let height = max_y - min_y;
        if width <= 0.0 || height <= 0.0 {
            return Err(CoreError::InvalidNormalizedCoord(
                "rectangle from corners must have non-zero width and height".to_string(),
            ));
        }
        Self::new(min_x, min_y, width, height)
    }

    /// Returns `true` if `p` lies inside or on the boundary of this rectangle.
    #[must_use]
    pub fn contains(&self, p: NormPoint) -> bool {
        p.x >= self.x && p.x <= self.x + self.width && p.y >= self.y && p.y <= self.y + self.height
    }

    /// Returns `true` if `self` and `other` share positive overlapping area.
    #[must_use]
    pub fn intersects(&self, other: &Self) -> bool {
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }

    /// Returns the smallest bounding rectangle covering both `self` and `other`.
    #[must_use]
    pub fn union(&self, other: &Self) -> Self {
        let min_x = self.x.min(other.x);
        let min_y = self.y.min(other.y);
        let max_x = (self.x + self.width).max(other.x + other.width).min(1.0);
        let max_y = (self.y + self.height).max(other.y + other.height).min(1.0);
        Self {
            x: min_x,
            y: min_y,
            width: (max_x - min_x).clamp(0.0, 1.0 - min_x),
            height: (max_y - min_y).clamp(0.0, 1.0 - min_y),
        }
    }

    /// Returns the geometric center of this rectangle.
    #[must_use]
    pub fn center(&self) -> NormPoint {
        NormPoint {
            x: (self.x + self.width * 0.5).clamp(0.0, 1.0),
            y: (self.y + self.height * 0.5).clamp(0.0, 1.0),
        }
    }
}

/// A four-corner quadrilateral in normalized page coordinates `[0.0, 1.0]`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NormQuad {
    pub corners: [NormPoint; 4],
}

impl NormQuad {
    /// Creates a validated normalized quadrilateral from four corner points.
    pub fn new(corners: [NormPoint; 4]) -> Result<Self, CoreError> {
        let c0 = NormPoint::new(corners[0].x, corners[0].y)?;
        let c1 = NormPoint::new(corners[1].x, corners[1].y)?;
        let c2 = NormPoint::new(corners[2].x, corners[2].y)?;
        let c3 = NormPoint::new(corners[3].x, corners[3].y)?;
        Ok(Self {
            corners: [c0, c1, c2, c3],
        })
    }

    /// Builds a clockwise normalized quadrilateral from an axis-aligned [`NormRect`].
    #[must_use]
    pub fn from_rect(rect: NormRect) -> Self {
        let right = (rect.x + rect.width).clamp(0.0, 1.0);
        let bottom = (rect.y + rect.height).clamp(0.0, 1.0);
        Self {
            corners: [
                NormPoint {
                    x: rect.x,
                    y: rect.y,
                },
                NormPoint {
                    x: right,
                    y: rect.y,
                },
                NormPoint {
                    x: right,
                    y: bottom,
                },
                NormPoint {
                    x: rect.x,
                    y: bottom,
                },
            ],
        }
    }

    /// Computes the axis-aligned bounding [`NormRect`] enclosing all four corners.
    #[must_use]
    pub fn bounding_rect(&self) -> NormRect {
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for c in &self.corners {
            min_x = min_x.min(c.x);
            min_y = min_y.min(c.y);
            max_x = max_x.max(c.x);
            max_y = max_y.max(c.y);
        }
        let min_x = min_x.clamp(0.0, 1.0);
        let min_y = min_y.clamp(0.0, 1.0);
        let max_x = max_x.clamp(min_x, 1.0);
        let max_y = max_y.clamp(min_y, 1.0);
        NormRect {
            x: min_x,
            y: min_y,
            width: (max_x - min_x).min(1.0 - min_x),
            height: (max_y - min_y).min(1.0 - min_y),
        }
    }
}

/// Palette color used for text annotations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AnnotationColor {
    Yellow,
    Green,
    Blue,
    Pink,
    Purple,
}

/// Visual annotation style attached to a text anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AnnotationStyle {
    Highlight { color: AnnotationColor },
    Underline { color: AnnotationColor },
}

impl AnnotationStyle {
    /// Returns the semantic color of this annotation style.
    #[must_use]
    pub const fn color(&self) -> AnnotationColor {
        match *self {
            Self::Highlight { color } | Self::Underline { color } => color,
        }
    }

    /// Returns a copy of this annotation style with `color` applied.
    #[must_use]
    pub const fn with_color(&self, color: AnnotationColor) -> Self {
        match *self {
            Self::Highlight { .. } => Self::Highlight { color },
            Self::Underline { .. } => Self::Underline { color },
        }
    }
}

/// Geometry and style payload of an immutable document anchor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AnchorPayload {
    Text {
        char_start: u32,
        char_end: u32,
        quad_points: Vec<NormQuad>,
        style: AnnotationStyle,
    },
    Region {
        norm_rect: NormRect,
        image_blob_hash: String,
        #[serde(default)]
        color: Option<AnnotationColor>,
    },
}

/// An immutable source-page anchor bound to a document excerpt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Anchor {
    pub id: AnchorId,
    pub doc_id: DocumentId,
    pub page_idx: u32,
    pub payload: AnchorPayload,
    pub created_at_ms: i64,
}

impl Anchor {
    /// Returns the normalized bounding rectangle to focus when jumping to this anchor.
    #[must_use]
    pub fn focus_rect(&self) -> Option<NormRect> {
        match &self.payload {
            AnchorPayload::Text { quad_points, .. } => {
                let mut iter = quad_points.iter().map(NormQuad::bounding_rect);
                let first = iter.next()?;
                Some(iter.fold(first, |acc, rect| acc.union(&rect)))
            }
            AnchorPayload::Region { norm_rect, .. } => Some(*norm_rect),
        }
    }
}

/// Content fingerprint used to match relocated document files across paths.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DocumentFingerprint {
    pub file_size: u64,
    pub head_tail_blake3: String,
}

/// Supported document formats in a GlossGraph workspace.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Default,
)]
pub enum DocumentFormat {
    #[default]
    Pdf,
    Image,
    Markdown,
    PlainText,
    Epub,
}

impl DocumentFormat {
    /// All supported lowercase file extensions (without leading dot).
    pub const SUPPORTED_EXTENSIONS: &'static [&'static str] = &[
        "pdf", "png", "jpg", "jpeg", "webp", "md", "markdown", "txt", "epub",
    ];

    /// Maps a file extension (case-insensitive, without leading dot) to a [`DocumentFormat`].
    #[must_use]
    pub fn from_extension(ext: &str) -> Option<Self> {
        if ext.eq_ignore_ascii_case("pdf") {
            Some(Self::Pdf)
        } else if ext.eq_ignore_ascii_case("png")
            || ext.eq_ignore_ascii_case("jpg")
            || ext.eq_ignore_ascii_case("jpeg")
            || ext.eq_ignore_ascii_case("webp")
        {
            Some(Self::Image)
        } else if ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown") {
            Some(Self::Markdown)
        } else if ext.eq_ignore_ascii_case("txt") {
            Some(Self::PlainText)
        } else if ext.eq_ignore_ascii_case("epub") {
            Some(Self::Epub)
        } else {
            None
        }
    }

    /// Infers [`DocumentFormat`] from a file path's extension.
    #[must_use]
    pub fn from_path(path: &std::path::Path) -> Option<Self> {
        path.extension()
            .and_then(|e| e.to_str())
            .and_then(Self::from_extension)
    }

    /// Infers [`DocumentFormat`] from a path string, falling back to [`DocumentFormat::Pdf`].
    #[must_use]
    pub fn from_path_str_or_default(path: &str) -> Self {
        Self::from_path(std::path::Path::new(path)).unwrap_or_default()
    }

    /// Returns a compact UI badge label for this document format.
    #[must_use]
    pub const fn badge_label(self) -> &'static str {
        match self {
            Self::Pdf => "PDF",
            Self::Image => "IMG",
            Self::Markdown => "MD",
            Self::PlainText => "TXT",
            Self::Epub => "EPUB",
        }
    }

    /// Returns the canonical storage string representation for SQLite persistence.
    #[must_use]
    pub const fn as_storage_str(self) -> &'static str {
        match self {
            Self::Pdf => "Pdf",
            Self::Image => "Image",
            Self::Markdown => "Markdown",
            Self::PlainText => "PlainText",
            Self::Epub => "Epub",
        }
    }

    /// Parses a storage string representation (case-insensitively) into a [`DocumentFormat`].
    #[must_use]
    pub fn from_storage_str(s: &str) -> Option<Self> {
        if s.eq_ignore_ascii_case("Pdf") {
            Some(Self::Pdf)
        } else if s.eq_ignore_ascii_case("Image") {
            Some(Self::Image)
        } else if s.eq_ignore_ascii_case("Markdown") {
            Some(Self::Markdown)
        } else if s.eq_ignore_ascii_case("PlainText") {
            Some(Self::PlainText)
        } else if s.eq_ignore_ascii_case("Epub") {
            Some(Self::Epub)
        } else {
            None
        }
    }

    /// Returns `true` if `ext` (case-insensitive, without leading dot) is a supported document extension.
    #[must_use]
    pub fn is_supported_extension(ext: &str) -> bool {
        Self::from_extension(ext).is_some()
    }
}

/// A registered document in the workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Document {
    pub id: DocumentId,
    pub title: String,
    pub file_path: String,
    #[serde(default)]
    pub relative_path: Option<String>,
    #[serde(default)]
    pub format: DocumentFormat,
    pub page_count: u32,
    pub fingerprint: DocumentFingerprint,
    pub created_at_ms: i64,
}

/// A knowledge card holding an optional immutable excerpt anchor and user Markdown notes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub id: CardId,
    #[serde(default)]
    pub seq_no: u64,
    pub anchor_id: Option<AnchorId>,
    #[serde(default)]
    pub extra_anchor_ids: Vec<AnchorId>,
    #[serde(default, alias = "title")]
    pub custom_title: Option<String>,
    #[serde(default)]
    pub color: Option<AnnotationColor>,
    pub excerpt_text: String,
    pub note_markdown: String,
    pub tags: Vec<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl Card {
    /// Returns all bound anchor IDs (primary `anchor_id` followed by `extra_anchor_ids` without duplicates).
    #[must_use]
    pub fn all_anchor_ids(&self) -> Vec<AnchorId> {
        let mut ids =
            Vec::with_capacity(usize::from(self.anchor_id.is_some()) + self.extra_anchor_ids.len());
        if let Some(primary) = self.anchor_id {
            ids.push(primary);
        }
        for &extra in &self.extra_anchor_ids {
            if !ids.contains(&extra) {
                ids.push(extra);
            }
        }
        ids
    }

    /// Returns `true` if `anchor_id` is bound to this card as either its primary or an extra anchor.
    #[must_use]
    pub fn has_anchor(&self, anchor_id: AnchorId) -> bool {
        self.anchor_id == Some(anchor_id) || self.extra_anchor_ids.contains(&anchor_id)
    }

    /// Returns the sequential `#N` label for this card (at least `#1`).
    #[must_use]
    pub fn seq_label(&self) -> String {
        format!("#{}", self.seq_no.max(1))
    }

    /// Returns the trimmed `custom_title` if it is non-empty, otherwise `None`.
    #[must_use]
    pub fn custom_title_trimmed(&self) -> Option<&str> {
        self.custom_title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
    }

    /// Returns the trimmed `custom_title` if set, otherwise falls back to [`Self::seq_label`].
    #[must_use]
    pub fn display_label(&self) -> String {
        self.custom_title_trimmed()
            .map(str::to_owned)
            .unwrap_or_else(|| self.seq_label())
    }

    /// Returns the trimmed `custom_title` if non-empty, otherwise falls back to `excerpt_text`.
    #[must_use]
    pub fn display_title(&self) -> &str {
        self.custom_title_trimmed()
            .unwrap_or(self.excerpt_text.as_str())
    }
}

/// A node in the mind map forest referencing a [`Card`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MindMapNode {
    pub id: MindMapNodeId,
    pub card_id: CardId,
    pub parent_id: Option<MindMapNodeId>,
    pub x: f32,
    pub y: f32,
    pub collapsed: bool,
    pub order_index: i32,
}

/// A directed semantic link from one [`Card`] to another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardLink {
    pub id: LinkId,
    pub source_id: CardId,
    pub target_id: CardId,
    pub label: Option<String>,
    pub created_at_ms: i64,
}
