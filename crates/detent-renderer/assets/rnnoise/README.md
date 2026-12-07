# RNNoise voice model

`voice.rnnn` is the `beguiling-drafter` model (`bd.rnnn`, 2018-08-30) from
[GregorR/rnnoise-models](https://github.com/GregorR/rnnoise-models), trained
for a voice signal (speech plus laughter and other human sounds) against
recording noise. FFmpeg's `arnndn` filter runs it for `audio_mix: VoiceStudio`.

The model repository states that, apart from its `tools/` folder and README,
"none of this work is creative and thus none of it is subject to copyright".
