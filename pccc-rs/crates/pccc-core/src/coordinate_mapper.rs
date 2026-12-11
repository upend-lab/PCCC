use thiserror::Error;

#[derive(Debug, Error)]
#[error("{0}")]
pub struct CoordinateError(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoordinateMapper {
    pub device_size: (u32, u32),
    pub video_size: (u32, u32),
    pub rotation: u16,
    pub crop: Option<(i32, i32, i32, i32)>,
}

fn check_positive_size(size: (u32, u32)) -> Result<(), CoordinateError> {
    if size.0 == 0 || size.1 == 0 {
        return Err(CoordinateError("size must contain two positive integers".into()));
    }
    Ok(())
}

fn unit(value: f64) -> Result<f64, CoordinateError> {
    if !value.is_finite() {
        return Err(CoordinateError("coordinates must be finite".into()));
    }
    Ok(value.clamp(0.0, 1.0))
}

impl CoordinateMapper {
    pub fn new(
        device_size: (u32, u32),
        video_size: (u32, u32),
        rotation: u16,
        crop: Option<(i32, i32, i32, i32)>,
    ) -> Result<Self, CoordinateError> {
        check_positive_size(device_size)?;
        check_positive_size(video_size)?;
        if !matches!(rotation, 0 | 90 | 180 | 270) {
            return Err(CoordinateError(
                "rotation must be clockwise 0, 90, 180 or 270 degrees".into(),
            ));
        }
        if let Some((left, top, width, height)) = crop {
            if left < 0
                || top < 0
                || width <= 0
                || height <= 0
                || (left as i64 + width as i64) > device_size.0 as i64
                || (top as i64 + height as i64) > device_size.1 as i64
            {
                return Err(CoordinateError("crop must fit within device display".into()));
            }
        }
        Ok(Self {
            device_size,
            video_size,
            rotation,
            crop,
        })
    }

    /// Aspect-fit video rectangle `(left, top, width, height)`, accounting for black bars.
    pub fn content_rect(
        &self,
        client_width: f64,
        client_height: f64,
    ) -> Result<(f64, f64, f64, f64), CoordinateError> {
        if !client_width.is_finite()
            || !client_height.is_finite()
            || client_width <= 0.0
            || client_height <= 0.0
        {
            return Err(CoordinateError(
                "client dimensions must be finite and positive".into(),
            ));
        }
        let (vw, vh) = (self.video_size.0 as f64, self.video_size.1 as f64);
        let scale = (client_width / vw).min(client_height / vh);
        let (width, height) = (vw * scale, vh * scale);
        Ok(((client_width - width) / 2.0, (client_height - height) / 2.0, width, height))
    }

    pub fn client_to_video(
        &self,
        x: f64,
        y: f64,
        client_width: f64,
        client_height: f64,
    ) -> Result<Option<(f64, f64)>, CoordinateError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(CoordinateError("coordinates must be finite".into()));
        }
        let (left, top, width, height) = self.content_rect(client_width, client_height)?;
        if x < left || x > left + width || y < top || y > top + height {
            return Ok(None);
        }
        Ok(Some((unit((x - left) / width)?, unit((y - top) / height)?)))
    }

    pub fn video_to_device(&self, x: f64, y: f64) -> Result<(f64, f64), CoordinateError> {
        let (mut x, mut y) = (unit(x)?, unit(y)?);
        match self.rotation {
            90 => {
                let nx = y;
                let ny = 1.0 - x;
                x = nx;
                y = ny;
            }
            180 => {
                x = 1.0 - x;
                y = 1.0 - y;
            }
            270 => {
                let nx = 1.0 - y;
                let ny = x;
                x = nx;
                y = ny;
            }
            _ => {}
        }
        if let Some((left, top, width, height)) = self.crop {
            let (dw, dh) = self.device_size;
            x = if dw > 1 {
                (left as f64 + x * (width - 1) as f64) / (dw - 1) as f64
            } else {
                0.0
            };
            y = if dh > 1 {
                (top as f64 + y * (height - 1) as f64) / (dh - 1) as f64
            } else {
                0.0
            };
        }
        Ok((x, y))
    }

    pub fn client_to_device(
        &self,
        x: f64,
        y: f64,
        client_width: f64,
        client_height: f64,
    ) -> Result<Option<(f64, f64)>, CoordinateError> {
        match self.client_to_video(x, y, client_width, client_height)? {
            None => Ok(None),
            Some((vx, vy)) => Ok(Some(self.video_to_device(vx, vy)?)),
        }
    }

    pub fn pixel_position(
        x: f64,
        y: f64,
        width: u32,
        height: u32,
    ) -> Result<(i32, i32), CoordinateError> {
        check_positive_size((width, height))?;
        let ux = unit(x)?;
        let uy = unit(y)?;
        let px = (ux * (width - 1) as f64).round_ties_even() as i32;
        let py = (uy * (height - 1) as f64).round_ties_even() as i32;
        Ok((px, py))
    }

    pub fn device_pixels(&self, x: f64, y: f64) -> Result<(i32, i32), CoordinateError> {
        Self::pixel_position(x, y, self.device_size.0, self.device_size.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_black_bars_and_rotation() {
        let mapper = CoordinateMapper::new((1080, 2400), (540, 1200), 90, None).unwrap();
        // Client 1080x1200 -> video 540x1200 fits height (scale 1.0), left bar 270..810
        assert!(mapper.client_to_device(100.0, 600.0, 1080.0, 1200.0).unwrap().is_none());
        let pt = mapper.client_to_device(270.0, 0.0, 1080.0, 1200.0).unwrap().unwrap();
        assert!((pt.0 - 0.0).abs() < 1e-12);
        assert!((pt.1 - 1.0).abs() < 1e-12);
        assert_eq!(mapper.device_pixels(1.0, 1.0).unwrap(), (1079, 2399));
        assert_eq!(CoordinateMapper::pixel_position(0.5, 0.5, 1, 1).unwrap(), (0, 0));
    }
}
