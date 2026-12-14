<#
.SYNOPSIS
  Slice 1 throughput benchmark: bounce-cli (release) vs an ffmpeg CLI on identical work.
  Both run through ~/.claude/hooks/run_heavy.ps1 when present (BelowNormal, affinity 0xFF00, 8 threads)
  so the comparison is like-for-like and the desktop stays responsive.

.EXAMPLE
  .\tools\bench_slice1.ps1 -Dir C:\MD_FastScratch\bounce_build\bench `
     -Bounce C:\MD_FastScratch\bounce_build\target\release\bounce-cli.exe -Ffmpeg C:\ffmpeg\bin\ffmpeg.exe
  (expects s44.wav = 10 min 44.1k/16-bit stereo and s96.wav = 10 min 96k/24-bit stereo in -Dir)
#>
param(
  [Parameter(Mandatory)][string]$Dir,
  [Parameter(Mandatory)][string]$Bounce,
  [Parameter(Mandatory)][string]$Ffmpeg,
  [double]$Seconds = 600
)
$ErrorActionPreference = 'Stop'
$heavy = Join-Path $HOME '.claude\hooks\run_heavy.ps1'

function Time-Run([string]$cmd) {
  $sw = [Diagnostics.Stopwatch]::StartNew()
  if (Test-Path $heavy) {
    & $heavy -Lock bouncebuild -Threads 8 -Cwd $Dir -Cmd "$cmd > NUL 2>&1" | Out-Null
  } else {
    cmd /c "$cmd > NUL 2>&1"
  }
  $rc = $LASTEXITCODE
  $sw.Stop()
  [pscustomobject]@{ secs = $sw.Elapsed.TotalSeconds; rc = $rc }
}

$cases = @(
  @{ name = 'FLAC L8, 44.1k/16 (verify off)';        tool = 'bounce'; cmd = "`"$Bounce`" convert s44.wav -o b1.flac --level 8 --overwrite --verify off" },
  @{ name = 'FLAC L8, 44.1k/16 (bit-exact verify)';  tool = 'bounce'; cmd = "`"$Bounce`" convert s44.wav -o b1v.flac --level 8 --overwrite" },
  @{ name = 'FLAC L8, 44.1k/16';                     tool = 'ffmpeg'; cmd = "`"$Ffmpeg`" -v error -y -i s44.wav -c:a flac -compression_level 8 f1.flac" },
  @{ name = 'MP3 CBR 320 (verify off)';              tool = 'bounce'; cmd = "`"$Bounce`" convert s44.wav -o b2.mp3 --bitrate 320k --overwrite --verify off" },
  @{ name = 'MP3 CBR 320';                           tool = 'ffmpeg'; cmd = "`"$Ffmpeg`" -v error -y -i s44.wav -c:a libmp3lame -b:a 320k f2.mp3" },
  @{ name = '3-way fan-out 96k/24 (verify off)';     tool = 'bounce'; cmd = "`"$Bounce`" convert s96.wav --overwrite --verify off -o m.flac --bits 24 -o a.flac --bits 16 --rate 44100 -o p.mp3 --bitrate 320k" },
  @{ name = '3-way fan-out 96k/24 (verify on)';      tool = 'bounce'; cmd = "`"$Bounce`" convert s96.wav --overwrite -o mv.flac --bits 24 -o av.flac --bits 16 --rate 44100 -o pv.mp3 --bitrate 320k" },
  @{ name = '3-way fan-out 96k/24 (soxr 28-bit)';    tool = 'ffmpeg'; cmd = "`"$Ffmpeg`" -v error -y -i s96.wav -map 0 -c:a flac fm.flac -map 0 -af aresample=resampler=soxr:precision=28 -ar 44100 -sample_fmt s16 -c:a flac fa.flac -map 0 -af aresample=resampler=soxr:precision=28 -ar 44100 -c:a libmp3lame -b:a 320k fp.mp3" },
  @{ name = '2-pass -14 LUFS -> FLAC (verify off)';  tool = 'bounce'; cmd = "`"$Bounce`" convert s44.wav -o n.flac --lufs -14 --overwrite --verify off" },
  @{ name = 'analyze 96k/24 (LUFS+TP+fake320+clip)'; tool = 'bounce'; cmd = "`"$Bounce`" analyze s96.wav" }
)

"| Case | Tool | Wall s | x realtime |"
"|---|---|---|---|"
foreach ($c in $cases) {
  $r = Time-Run $c.cmd
  $x = if ($r.secs -gt 0) { $Seconds / $r.secs } else { 0 }
  "| {0} | {1} | {2:N2} | {3:N0}x{4} |" -f $c.name, $c.tool, $r.secs, $x, $(if ($r.rc -ne 0) { " (rc=$($r.rc))" } else { '' })
}
