# 4P Studio icon tooling (no external tools needed).
#
#   icon.ps1 -From <png>           -> builds assets\icon.png + assets\icon.ico from your artwork
#   icon.ps1 -Make                 -> rebuilds them from assets\icon-source.png (placeholder art if missing)
#   icon.ps1 -Embed <exe> [-Ico f] -> writes the .ico into an .exe as its application icon
#
# To change the artwork: replace assets\icon-source.png (square, 256px or larger), delete
# assets\icon.png + assets\icon.ico, then run update.bat.
param(
    [switch]$Make,
    [string]$From,
    [string]$Embed,
    [string]$Ico
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$assets = Join-Path $root 'assets'
if (-not $Ico) { $Ico = Join-Path $assets 'icon.ico' }

Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.IO;
using System.Runtime.InteropServices;

public static class FourPIcon
{
    static GraphicsPath Rounded(RectangleF r, float rad)
    {
        float d = rad * 2f;
        GraphicsPath p = new GraphicsPath();
        p.AddArc(r.X, r.Y, d, d, 180, 90);
        p.AddArc(r.Right - d, r.Y, d, d, 270, 90);
        p.AddArc(r.Right - d, r.Bottom - d, d, d, 0, 90);
        p.AddArc(r.X, r.Bottom - d, d, d, 90, 90);
        p.CloseFigure();
        return p;
    }

    // Placeholder mark: a dark rounded tile holding a 2x2 grid of pads ("four pads").
    public static Bitmap Render(int size)
    {
        Bitmap bmp = new Bitmap(size, size, PixelFormat.Format32bppArgb);
        using (Graphics g = Graphics.FromImage(bmp))
        {
            g.SmoothingMode = SmoothingMode.AntiAlias;
            g.PixelOffsetMode = PixelOffsetMode.HighQuality;
            g.Clear(Color.Transparent);
            float s = size;
            RectangleF tile = new RectangleF(s * 0.03f, s * 0.03f, s * 0.94f, s * 0.94f);
            using (GraphicsPath tp = Rounded(tile, s * 0.21f))
            using (LinearGradientBrush bg = new LinearGradientBrush(tile,
                       Color.FromArgb(255, 0x2A, 0x33, 0x3F), Color.FromArgb(255, 0x12, 0x16, 0x1A), 90f))
            {
                g.FillPath(bg, tp);
                if (size >= 48)
                    using (Pen edge = new Pen(Color.FromArgb(255, 0x3A, 0x47, 0x57), Math.Max(1f, s * 0.012f)))
                        g.DrawPath(edge, tp);
            }

            Color[] pads = {
                Color.FromArgb(255, 0xFF, 0x6E, 0x30), // orange
                Color.FromArgb(255, 0x22, 0xD3, 0xA6), // teal
                Color.FromArgb(255, 0xA7, 0x8B, 0xFA), // violet
                Color.FromArgb(255, 0xE5, 0xA9, 0x3C), // amber
            };
            float margin = s * 0.20f, gap = s * 0.075f;
            float pad = (s - margin * 2f - gap) / 2f;
            for (int i = 0; i < 4; i++)
            {
                float x = margin + (i % 2) * (pad + gap);
                float y = margin + (i / 2) * (pad + gap);
                RectangleF r = new RectangleF(x, y, pad, pad);
                using (GraphicsPath pp = Rounded(r, pad * 0.26f))
                {
                    Color c = pads[i];
                    Color top = Color.FromArgb(255, Math.Min(255, c.R + 34), Math.Min(255, c.G + 34), Math.Min(255, c.B + 34));
                    using (LinearGradientBrush b = new LinearGradientBrush(r, top, c, 90f))
                        g.FillPath(b, pp);
                }
            }
        }
        return bmp;
    }

    static byte[] Png(Bitmap b)
    {
        using (MemoryStream ms = new MemoryStream()) { b.Save(ms, ImageFormat.Png); return ms.ToArray(); }
    }

    // Classic 32-bit DIB icon image (XOR bitmap + AND mask) for small sizes.
    static byte[] Dib(Bitmap b)
    {
        int w = b.Width, h = b.Height;
        int maskStride = ((w + 31) / 32) * 4;
        using (MemoryStream ms = new MemoryStream())
        using (BinaryWriter bw = new BinaryWriter(ms))
        {
            bw.Write(40); bw.Write(w); bw.Write(h * 2); bw.Write((short)1); bw.Write((short)32);
            bw.Write(0); bw.Write(w * h * 4 + maskStride * h); bw.Write(0); bw.Write(0); bw.Write(0); bw.Write(0);
            for (int y = h - 1; y >= 0; y--)
                for (int x = 0; x < w; x++)
                {
                    Color c = b.GetPixel(x, y);
                    bw.Write(c.B); bw.Write(c.G); bw.Write(c.R); bw.Write(c.A);
                }
            for (int y = h - 1; y >= 0; y--)
            {
                byte[] row = new byte[maskStride];
                for (int x = 0; x < w; x++)
                    if (b.GetPixel(x, y).A == 0) row[x / 8] |= (byte)(0x80 >> (x % 8));
                bw.Write(row);
            }
            return ms.ToArray();
        }
    }

    // High-quality downscale of user artwork to a square icon size.
    static Bitmap Resample(Bitmap src, int size)
    {
        Bitmap bmp = new Bitmap(size, size, PixelFormat.Format32bppArgb);
        using (Graphics g = Graphics.FromImage(bmp))
        using (ImageAttributes attr = new ImageAttributes())
        {
            g.Clear(Color.Transparent);
            g.CompositingMode = CompositingMode.SourceCopy;
            g.InterpolationMode = InterpolationMode.HighQualityBicubic;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            g.PixelOffsetMode = PixelOffsetMode.HighQuality;
            attr.SetWrapMode(WrapMode.TileFlipXY);
            g.DrawImage(src, new Rectangle(0, 0, size, size), 0, 0, src.Width, src.Height, GraphicsUnit.Pixel, attr);
        }
        return bmp;
    }

    public static void MakeFrom(string srcPath, string pngPath, string icoPath)
    {
        using (Bitmap src = new Bitmap(srcPath))
            Write(sz => Resample(src, sz), pngPath, icoPath);
    }

    public static void Make(string pngPath, string icoPath)
    {
        Write(Render, pngPath, icoPath);
    }

    static void Write(Func<int, Bitmap> render, string pngPath, string icoPath)
    {
        using (Bitmap big = render(256)) big.Save(pngPath, ImageFormat.Png);
        int[] sizes = { 16, 20, 24, 32, 40, 48, 64, 128, 256 };
        List<byte[]> blobs = new List<byte[]>();
        foreach (int sz in sizes)
            using (Bitmap b = render(sz)) blobs.Add(sz >= 128 ? Png(b) : Dib(b));
        using (FileStream fs = File.Create(icoPath))
        using (BinaryWriter bw = new BinaryWriter(fs))
        {
            bw.Write((short)0); bw.Write((short)1); bw.Write((short)sizes.Length);
            int offset = 6 + 16 * sizes.Length;
            for (int i = 0; i < sizes.Length; i++)
            {
                bw.Write((byte)(sizes[i] >= 256 ? 0 : sizes[i])); bw.Write((byte)(sizes[i] >= 256 ? 0 : sizes[i]));
                bw.Write((byte)0); bw.Write((byte)0); bw.Write((short)1); bw.Write((short)32);
                bw.Write(blobs[i].Length); bw.Write(offset);
                offset += blobs[i].Length;
            }
            foreach (byte[] blob in blobs) bw.Write(blob);
        }
    }

    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern IntPtr BeginUpdateResource(string file, bool deleteExisting);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool UpdateResource(IntPtr h, IntPtr type, IntPtr name, ushort lang, byte[] data, uint size);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool EndUpdateResource(IntPtr h, bool discard);

    // Copies every image of an .ico into the exe as RT_ICON + one RT_GROUP_ICON (id 1).
    public static void Embed(string exePath, string icoPath)
    {
        byte[] ico = File.ReadAllBytes(icoPath);
        int count = BitConverter.ToUInt16(ico, 4);
        IntPtr h = BeginUpdateResource(exePath, false);
        if (h == IntPtr.Zero) throw new Exception("BeginUpdateResource failed: " + Marshal.GetLastWin32Error());
        using (MemoryStream grp = new MemoryStream())
        using (BinaryWriter gw = new BinaryWriter(grp))
        {
            gw.Write((short)0); gw.Write((short)1); gw.Write((short)count);
            for (int i = 0; i < count; i++)
            {
                int e = 6 + 16 * i;
                int len = BitConverter.ToInt32(ico, e + 8);
                int off = BitConverter.ToInt32(ico, e + 12);
                byte[] img = new byte[len];
                Buffer.BlockCopy(ico, off, img, 0, len);
                if (!UpdateResource(h, (IntPtr)3, (IntPtr)(i + 1), 1033, img, (uint)len))
                    throw new Exception("UpdateResource(RT_ICON) failed: " + Marshal.GetLastWin32Error());
                gw.Write(ico, e, 12);          // width, height, colors, reserved, planes, bpp, size
                gw.Write((short)(i + 1));      // resource id instead of file offset
            }
            byte[] g = grp.ToArray();
            if (!UpdateResource(h, (IntPtr)14, (IntPtr)1, 1033, g, (uint)g.Length))
                throw new Exception("UpdateResource(RT_GROUP_ICON) failed: " + Marshal.GetLastWin32Error());
        }
        if (!EndUpdateResource(h, false)) throw new Exception("EndUpdateResource failed: " + Marshal.GetLastWin32Error());
    }
}
"@

if ($From) {
    New-Item -ItemType Directory -Force $assets | Out-Null
    [FourPIcon]::MakeFrom((Resolve-Path $From).Path, (Join-Path $assets 'icon.png'), (Join-Path $assets 'icon.ico'))
    Write-Host "  icon built from $From -> assets\icon.png, assets\icon.ico"
}
elseif ($Make) {
    New-Item -ItemType Directory -Force $assets | Out-Null
    $source = Join-Path $assets 'icon-source.png'
    if (Test-Path $source) {
        [FourPIcon]::MakeFrom($source, (Join-Path $assets 'icon.png'), (Join-Path $assets 'icon.ico'))
        Write-Host "  icon built from assets\icon-source.png"
    } else {
        [FourPIcon]::Make((Join-Path $assets 'icon.png'), (Join-Path $assets 'icon.ico'))
        Write-Host "  icon generated -> assets\icon.png, assets\icon.ico (placeholder art)"
    }
}
if ($Embed) {
    [FourPIcon]::Embed((Resolve-Path $Embed).Path, (Resolve-Path $Ico).Path)
    Write-Host "  icon embedded  -> $Embed"
}
