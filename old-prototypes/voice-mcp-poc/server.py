from mcp.server.fastmcp import FastMCP
import threading
mcp=FastMCP('local-voice')
lock=threading.Lock()
model=None
@mcp.tool()
def listen(seconds:int=10)->str:
    '''With user permission, record microphone for 1–60 seconds and transcribe locally.'''
    global model
    if not 1<=seconds<=60: raise ValueError('Invalid duration')
    import sounddevice as sd
    from faster_whisper import WhisperModel
    with lock:
        if model is None: model=WhisperModel('small',device='cpu',compute_type='int8')
        audio=sd.rec(seconds*16000,samplerate=16000,channels=1,dtype='float32')
        sd.wait()
        segments,_=model.transcribe(audio.flatten(),vad_filter=True)
        return ' '.join(s.text.strip() for s in segments)
@mcp.tool()
def speak(text:str)->str:
    '''Speak a concise response using the system voice.'''
    import pyttsx3
    with lock:
        engine=pyttsx3.init()
        try:
            engine.say(text)
            engine.runAndWait()
        finally: engine.stop()
    return 'Playback finished.'
@mcp.tool()
def voice_status()->str:
    '''Check default microphone.'''
    import sounddevice as sd
    return str(sd.query_devices(kind='input'))
if __name__=='__main__': mcp.run(transport='stdio')
