//! The separator layout, ownership and residual checks are independent
//! of the local geometry used to integrate a control volume.
use super::{
    Axis, Bounds, CollisionMesh, Error, Point, Result, Scale, Shape, Source, Split, connectivity,
    integral::Integral,
    prism::Column,
    shell::{Section, Shell},
};

pub(super) enum Piece<'a> {
    Prism(Column),
    Shell(Section<'a>),
}

impl Source {
    pub(super) fn local<'a>(
        &self,
        mesh: &'a CollisionMesh,
        scale: &Scale,
        p: [usize; 3],
    ) -> Result<Piece<'a>> {
        match self.shape {
            Shape::Prism(rectangle) => Ok(Piece::Prism(rectangle.local(p)?)),
            Shape::Shell { orientation } => {
                let shell = Shell::with_orientation(mesh, scale, orientation)?;
                Ok(Piece::Shell(shell.local(p)?))
            }
        }
    }
}

impl Piece<'_> {
    pub(super) fn classify(&self, cell: usize) -> Result<Option<Split>> {
        match self {
            Self::Prism(column) => column.split(Bounds::CELL, cell),
            Self::Shell(section) => connectivity::classify(section, cell),
        }
    }

    pub(super) fn check_part(&self, bounds: Bounds, cell: usize) -> Result<()> {
        match self {
            Self::Prism(column) => {
                if column.split(bounds, cell)?.is_some() {
                    return Err(Error::UnresolvedCell { cell });
                }
                Ok(())
            }
            Self::Shell(section) => connectivity::check_part(section, bounds, cell),
        }
    }

    pub(super) fn volume(&self, bounds: Bounds) -> Result<Integral> {
        match self {
            Self::Prism(c) => c.volume(bounds),
            Self::Shell(s) => s.volume(bounds),
        }
    }

    pub(super) fn aperture(&self, bounds: Bounds, axis: Axis, at: f64) -> Result<Integral> {
        if (0..3).any(|d| bounds.lo[d] >= bounds.hi[d]) {
            return Ok(Integral::default());
        }
        match self {
            Self::Prism(c) => c.aperture(bounds, axis, at),
            Self::Shell(s) => s.aperture(bounds, axis, at),
        }
    }

    pub(super) fn walls(
        &self,
        bounds: Bounds,
        emit: impl FnMut(Point, Integral) -> Result<()>,
    ) -> Result<()> {
        match self {
            Self::Prism(c) => c.walls(bounds, emit),
            Self::Shell(s) => s.walls(bounds, emit),
        }
    }
}
