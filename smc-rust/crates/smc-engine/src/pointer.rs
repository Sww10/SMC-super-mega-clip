//! The mouse pointer, which Windows gives apart from the picture of a monitor. Drawn on the card.

use windows::core::Result;
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    IDXGIOutputDuplication, DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_POINTER_SHAPE_INFO, DXGI_OUTDUPL_POINTER_SHAPE_TYPE,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME,
};

use crate::made_one;

/// Made from `pointer.hlsl`, see there.
const CORNERS: &[u8] = include_bytes!("pointer_vs.cso");
const COLOURS: &[u8] = include_bytes!("pointer_ps.cso");

pub struct Pointer {
    device: ID3D11Device,
    corners: ID3D11VertexShader,
    colours: ID3D11PixelShader,
    /// Laid over the picture, and turning it around where the pointer says so.
    over: ID3D11BlendState,
    turn: ID3D11BlendState,
    /// Both layers of the pointer as it looks now, and its size.
    shape: Option<([ID3D11ShaderResourceView; 2], (u32, u32))>,
    place: (i32, i32),
    visible: bool,
}

impl Pointer {
    pub fn new(device: &ID3D11Device) -> Result<Pointer> {
        // SAFETY: plain calls; the bytes are whole shaders made by the compiler of Windows.
        unsafe {
            let (mut corners, mut colours) = (None, None);
            device.CreateVertexShader(CORNERS, None, Some(&mut corners))?;
            device.CreatePixelShader(COLOURS, None, Some(&mut colours))?;
            let blend = |from, to| {
                let mut one = D3D11_BLEND_DESC::default();
                one.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                    BlendEnable: true.into(),
                    SrcBlend: from,
                    DestBlend: to,
                    BlendOp: D3D11_BLEND_OP_ADD,
                    SrcBlendAlpha: D3D11_BLEND_ZERO,
                    DestBlendAlpha: D3D11_BLEND_ONE,
                    BlendOpAlpha: D3D11_BLEND_OP_ADD,
                    RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
                };
                let mut made = None;
                device.CreateBlendState(&one, Some(&mut made)).and_then(|()| made_one(made))
            };
            Ok(Pointer {
                over: blend(D3D11_BLEND_ONE, D3D11_BLEND_INV_SRC_ALPHA)?,
                turn: blend(D3D11_BLEND_INV_DEST_COLOR, D3D11_BLEND_INV_SRC_COLOR)?,
                corners: made_one(corners)?,
                colours: made_one(colours)?,
                device: device.clone(),
                shape: None,
                place: (0, 0),
                visible: false,
            })
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible && self.shape.is_some()
    }

    /// Another monitor: the mouse is not there until Windows says so.
    pub fn leave(&mut self) {
        self.visible = false;
    }

    /// What came with a picture of the monitor.
    pub fn follow(&mut self, info: &DXGI_OUTDUPL_FRAME_INFO, from: &IDXGIOutputDuplication) -> Result<()> {
        if info.LastMouseUpdateTime == 0 {
            return Ok(());
        }
        let p = info.PointerPosition;
        self.visible = p.Visible.as_bool();
        if self.visible {
            self.place = (p.Position.x, p.Position.y);
        }
        if info.PointerShapeBufferSize == 0 {
            return Ok(()); // it looks as before
        }
        let (mut bytes, mut used, mut s) = (vec![0u8; info.PointerShapeBufferSize as usize], 0, DXGI_OUTDUPL_POINTER_SHAPE_INFO::default());
        // SAFETY: the buffer has the size Windows asked for.
        unsafe { from.GetFramePointerShape(info.PointerShapeBufferSize, bytes.as_mut_ptr().cast(), &mut used, &mut s)? };
        let Some((layers, size)) = layers(&bytes, DXGI_OUTDUPL_POINTER_SHAPE_TYPE(s.Type as i32), (s.Width, s.Height), s.Pitch) else {
            return Ok(());
        };
        self.shape = Some(([self.picture(&layers[0], size)?, self.picture(&layers[1], size)?], size));
        Ok(())
    }

    fn picture(&self, data: &[u8], (w, h): (u32, u32)) -> Result<ID3D11ShaderResourceView> {
        let d = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let what = D3D11_SUBRESOURCE_DATA { pSysMem: data.as_ptr().cast(), SysMemPitch: w * 4, SysMemSlicePitch: 0 };
        debug_assert_eq!(data.len(), (w * h * 4) as usize);
        let (mut t, mut view) = (None, None);
        // SAFETY: `data` holds w × h points of 4 bytes, as `layers` makes them.
        unsafe {
            self.device.CreateTexture2D(&d, Some(&what), Some(&mut t))?;
            self.device.CreateShaderResourceView(&made_one(t)?, None, Some(&mut view))?;
        }
        made_one(view)
    }

    /// Draw it where it is.
    pub fn draw(&self, context: &ID3D11DeviceContext, on: &ID3D11RenderTargetView) {
        let Some((layers, (w, h))) = &self.shape else { return };
        let place = D3D11_VIEWPORT {
            TopLeftX: self.place.0 as f32,
            TopLeftY: self.place.1 as f32,
            Width: *w as f32,
            Height: *h as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        // SAFETY: plain drawing calls with objects that live as long as `self`.
        unsafe {
            context.OMSetRenderTargets(Some(&[Some(on.clone())]), None);
            context.RSSetViewports(Some(&[place]));
            context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.corners, None);
            context.PSSetShader(&self.colours, None);
            for (layer, blend) in layers.iter().zip([&self.over, &self.turn]) {
                context.PSSetShaderResources(0, Some(&[Some(layer.clone())]));
                context.OMSetBlendState(blend, None, u32::MAX);
                context.Draw(3, 0);
            }
            context.OMSetRenderTargets(None, None);
        }
    }
}

/// Two pictures, and how big they are.
type Looks = ([Vec<u8>; 2], (u32, u32));

/// The three kinds of pointers as two pictures of blue, green, red, how solid: one to lay over, its colours
/// already multiplied, and one that is white where the colours below turn around (the cursor in a text).
fn layers(b: &[u8], kind: DXGI_OUTDUPL_POINTER_SHAPE_TYPE, (w, h): (u32, u32), pitch: u32) -> Option<Looks> {
    let one_bit = kind == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME;
    // Such a pointer has two masks below each other.
    let h = if one_bit { h / 2 } else { h };
    let needs = pitch as usize * h as usize * if one_bit { 2 } else { 1 };
    let row = if one_bit { w.div_ceil(8) } else { w * 4 };
    if w == 0 || h == 0 || pitch < row || b.len() < needs {
        return None;
    }
    let (mut over, mut turn) = (vec![], vec![]);
    for y in 0..h as usize {
        for x in 0..w as usize {
            let (o, t) = if one_bit {
                let bit = |row: usize| b[row * pitch as usize + x / 8] >> (7 - x % 8) & 1 == 1;
                match (bit(y), bit(y + h as usize)) {
                    (false, false) => ([0, 0, 0, 255], [0; 4]),
                    (false, true) => ([255; 4], [0; 4]),
                    (true, false) => ([0; 4], [0; 4]),
                    (true, true) => ([0; 4], [255; 4]),
                }
            } else {
                let i = y * pitch as usize + x * 4;
                let p = [b[i], b[i + 1], b[i + 2], b[i + 3]];
                match kind {
                    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR => {
                        let m = |v: u8| (u32::from(v) * u32::from(p[3]) / 255) as u8;
                        ([m(p[0]), m(p[1]), m(p[2]), p[3]], [0; 4])
                    }
                    // Here 0 means solid, and the others turn the colours below around by this much.
                    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR if p[3] == 0 => ([p[0], p[1], p[2], 255], [0; 4]),
                    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR => ([0; 4], [p[0], p[1], p[2], 255]),
                    _ => return None,
                }
            };
            over.extend(o);
            turn.extend(t);
        }
    }
    Some(([over, turn], (w, h)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_kinds_of_pointers() {
        // One row of four points: black, white, nothing, turned around.
        let b = [0b0011_0000u8, 0, 0b0101_0000, 0];
        let ([over, turn], size) = layers(&b, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME, (4, 2), 2).unwrap();
        assert_eq!(size, (4, 1));
        assert_eq!(over, [[0, 0, 0, 255], [255; 4], [0; 4], [0; 4]].concat());
        assert_eq!(turn, [[0; 4], [0; 4], [0; 4], [255; 4]].concat());

        let b = [200u8, 100, 0, 51, 9, 9, 9, 0];
        let ([over, turn], _) = layers(&b, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR, (2, 1), 8).unwrap();
        assert_eq!((over, turn), (vec![40, 20, 0, 51, 0, 0, 0, 0], vec![0; 8]));

        let b = [1u8, 2, 3, 0, 255, 255, 255, 255];
        let ([over, turn], _) = layers(&b, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR, (2, 1), 8).unwrap();
        assert_eq!((over, turn), (vec![1, 2, 3, 255, 0, 0, 0, 0], vec![0, 0, 0, 0, 255, 255, 255, 255]));

        assert!(layers(&b, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR, (2, 2), 8).is_none(), "less than it says");
    }
}
