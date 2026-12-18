#!/usr/bin/env python3
# Segment-parallel HLS encoding benchmark (ADR 0024): one ffmpeg against
# two workers on consecutive segment ranges. Needs /tmp/bench/src.mkv (a
# 10-minute 1080p source, see docs/performance.md) and jellyfin-ffmpeg (JELLYFIN_FFMPEG_DIR).
import subprocess, time, os, sys, shutil, resource
T=os.path.join(os.environ['JELLYFIN_FFMPEG_DIR'], 'ffmpeg')
SRC='/tmp/bench/src.mkv'
def args(out, start, count, threads):
    a=['-hide_banner','-loglevel','error','-analyzeduration','200M','-probesize','1G']
    if start>0: a+=['-ss',str(start*6)]
    a+=['-i','file:'+SRC,'-map_metadata','-1','-map_chapters','-1','-threads',str(threads),'-map','0:0','-map','0:1',
        '-codec:v:0','libx264','-preset','veryfast','-crf','23','-maxrate','8000000','-bufsize','16000000',
        '-x264opts:0','subme=0:me_range=16:rc_lookahead=10:me=hex:open_gop=0',
        '-force_key_frames:0','expr:gte(t,n_forced*6)','-sc_threshold:v:0','0',
        '-vf','setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709,format=yuv420p',
        '-codec:a:0','aac','-ab','256000','-ac','2']
    if count: a+=['-t',str(count*6)]
    a+=['-copyts','-avoid_negative_ts','disabled','-max_muxing_queue_size','2048','-f','hls','-max_delay','5000000',
        '-hls_time','6','-hls_segment_type','mpegts','-start_number',str(start),'-hls_segment_filename',out+'/s%d.ts',
        '-hls_playlist_type','vod','-hls_list_size','0','-y',out+f'/p{start}.m3u8']
    return [T]+a
def run(name, workers):
    out='/tmp/bench/'+name; shutil.rmtree(out, ignore_errors=True); os.makedirs(out)
    t0=time.time(); procs=[]
    before=resource.getrusage(resource.RUSAGE_CHILDREN)
    for (start,count,threads) in workers:
        procs.append(subprocess.Popen(args(out,start,count,threads)))
    marks={}
    def done(i): return os.path.exists(f'{out}/s{i+1}.ts')
    while len(marks)<2:
        for k in (0,20):
            if k not in marks and done(k): marks[k]=round(time.time()-t0,2)
        time.sleep(0.05)
    for p in procs: p.kill()
    for p in procs: p.wait()
    after=resource.getrusage(resource.RUSAGE_CHILDREN)
    cpu=round((after.ru_utime-before.ru_utime)+(after.ru_stime-before.ru_stime),1)
    print(name, 'first segment', marks[0], 's; segment 20', marks[20], 's; cpu', cpu, 's', flush=True)
run('one', [(0,0,0)])
run('two', [(0,10,1),(10,0,1)])
