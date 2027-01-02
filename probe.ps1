$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$null = [Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType = WindowsRuntime]
$null = [Windows.Graphics.Imaging.SoftwareBitmap, Windows.Foundation, ContentType = WindowsRuntime]
$null = [Windows.Storage.Streams.DataWriter, Windows.Foundation, ContentType = WindowsRuntime]
$asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
function Await($op, $type) { $t = $asTask.MakeGenericMethod($type).Invoke($null, @($op)); $t.Wait(); $t.Result }
Add-Type -ReferencedAssemblies System.Drawing @'
using System; using System.Drawing; using System.Drawing.Drawing2D; using System.Drawing.Imaging; using System.Runtime.InteropServices;
public static class Pic {
  public static byte[] Whole(Bitmap b) { int w = b.Width, h = b.Height; var d = b.LockBits(new Rectangle(0, 0, w, h), ImageLockMode.ReadOnly, PixelFormat.Format24bppRgb);
    var raw = new byte[d.Stride * h]; Marshal.Copy(d.Scan0, raw, 0, raw.Length); b.UnlockBits(d); var o = new byte[w * h];
    for (int y = 0; y < h; y++) for (int x = 0; x < w; x++) o[y * w + x] = raw[y * d.Stride + x * 3]; return o; }
  public static byte[] Grey(Bitmap page, int top, int w, int h, bool flip) {
    using (var b = new Bitmap(w, h, PixelFormat.Format24bppRgb)) {
      using (var g = Graphics.FromImage(b)) { g.InterpolationMode = InterpolationMode.HighQualityBicubic; g.PixelOffsetMode = PixelOffsetMode.HighQuality;
        g.DrawImage(page, new Rectangle(0, 0, w, h), new Rectangle(0, top, 1920, 1080), GraphicsUnit.Pixel); }
      var d = b.LockBits(new Rectangle(0, 0, w, h), ImageLockMode.ReadOnly, PixelFormat.Format24bppRgb);
      var raw = new byte[d.Stride * h]; Marshal.Copy(d.Scan0, raw, 0, raw.Length); b.UnlockBits(d);
      var o = new byte[w * h];
      for (int y = 0; y < h; y++) for (int x = 0; x < w; x++) { int i = y * d.Stride + x * 3; int v = (raw[i] * 29 + raw[i+1] * 150 + raw[i+2] * 77) >> 8; o[y * w + x] = (byte)(flip ? 255 - v : v); }
      return o; } } }
'@
$engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
"language $($engine.RecognizerLanguage.LanguageTag) largest $([Windows.Media.Ocr.OcrEngine]::MaxImageDimension) cores $env:NUMBER_OF_PROCESSORS"
foreach ($f in Get-ChildItem sheets/*.png) {
  $b = [System.Drawing.Bitmap]::FromFile($f.FullName); $w = $b.Width; $h = $b.Height
  $bytes = [Pic]::Whole($b); $buffer = [System.Runtime.InteropServices.WindowsRuntime.WindowsRuntimeBufferExtensions]::AsBuffer($bytes)
  $bmp = [Windows.Graphics.Imaging.SoftwareBitmap]::CreateCopyFromBuffer($buffer, [Windows.Graphics.Imaging.BitmapPixelFormat]::Gray8, $w, $h)
  $sw = [Diagnostics.Stopwatch]::StartNew()
  $r = Await ($engine.RecognizeAsync($bmp)) ([Windows.Media.Ocr.OcrResult]); "$($f.Name) $($sw.ElapsedMilliseconds) ms"
  $lines = @($r.Lines | ForEach-Object { , @($_.Words | ForEach-Object { , @($_.Text, $_.BoundingRect.X, $_.BoundingRect.Y, $_.BoundingRect.Width, $_.BoundingRect.Height) }) })
  (@{ top = $f.BaseName; lines = $lines } | ConvertTo-Json -Compress -Depth 6) | Add-Content -Encoding utf8 read.jsonl
}
