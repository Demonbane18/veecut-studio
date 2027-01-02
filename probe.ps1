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
$page = [System.Drawing.Bitmap]::FromFile("$PWD\page.png")
foreach ($flip in $false, $true) { foreach ($scale in 1.0, 1.33, 1.5, 2.0, 2.5, 3.0) {
  $ms = 0
  foreach ($top in 0, 300, 700, 1100, 1700, 2250, 2900, 3400, 4000, 4400, 4920) {
    $w = [int](1920 * $scale); $h = [int](1080 * $scale)
    $bytes = [Pic]::Grey($page, $top, $w, $h, $flip)
    $buffer = [System.Runtime.InteropServices.WindowsRuntime.WindowsRuntimeBufferExtensions]::AsBuffer($bytes)
    $bmp = [Windows.Graphics.Imaging.SoftwareBitmap]::CreateCopyFromBuffer($buffer, [Windows.Graphics.Imaging.BitmapPixelFormat]::Gray8, $w, $h)
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $r = Await ($engine.RecognizeAsync($bmp)) ([Windows.Media.Ocr.OcrResult]); $ms += $sw.ElapsedMilliseconds
    $lines = @($r.Lines | ForEach-Object { , @($_.Words | ForEach-Object { , @($_.Text, [math]::Round($_.BoundingRect.X / $scale, 1), [math]::Round($_.BoundingRect.Y / $scale, 1), [math]::Round($_.BoundingRect.Width / $scale, 1), [math]::Round($_.BoundingRect.Height / $scale, 1)) }) })
    (@{ scale = $scale; flip = $flip; top = $top; lines = $lines } | ConvertTo-Json -Compress -Depth 6) | Add-Content -Encoding utf8 read.jsonl
  }
  "flip $flip scale $scale : $([int]($ms / 11)) ms a picture"
} }
