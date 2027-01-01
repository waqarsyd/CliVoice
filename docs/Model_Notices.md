# Model and dependency notices

CliVoice downloads speech-model files from their upstream release repositories on setup. The Windows app archive contains the executable and launchers. Speech models are downloaded separately.

| Component | Attribution and terms |
| --- | --- |
| Qwen3-ASR 0.6B | Qwen Team. Apache 2.0. [Official model card and license](https://huggingface.co/Qwen/Qwen3-ASR-0.6B) |
| Supertonic 3 | Supertone Inc. The code and model have separate terms. The OpenRAIL-M model terms and the use restrictions in Attachment A apply to the model and the quantized files. [Official model license](https://huggingface.co/Supertone/supertonic-3/blob/main/LICENSE) · [Sherpa ONNX conversion](https://github.com/k2-fsa/sherpa/blob/master/docs/source/onnx/tts/supertonic.rst) |
| Speaker embedding from 3D-Speaker | Apache 2.0. [3D-Speaker license](https://github.com/modelscope/3D-Speaker/blob/main/LICENSE) · [Sherpa ONNX model release](https://github.com/k2-fsa/sherpa-onnx/releases/tag/speaker-recongition-models) |
| Silero VAD | Silero Team. MIT. [Project license](https://github.com/snakers4/silero-vad/blob/master/LICENSE) |
| Sherpa ONNX and its native libraries | See the upstream licenses and notices, including the ONNX Runtime notices for its native library. [Sherpa ONNX license](https://github.com/k2-fsa/sherpa-onnx/blob/master/LICENSE) · [ONNX Runtime notices](https://github.com/microsoft/onnxruntime/blob/main/ThirdPartyNotices.txt) |

Downloaded models and native libraries each retain their upstream terms. Keep the applicable license texts and notices with any files you redistribute. Supertonic model redistribution has additional requirements in sections III and IV of its license. [Supertonic 3 OpenRAIL-M text](https://huggingface.co/Supertone/supertonic-3/blob/main/LICENSE)
