# Third-party OCR notices

## PP-OCRv5 Mobile

PaddlePaddle publishes the [detector](https://huggingface.co/PaddlePaddle/PP-OCRv5_mobile_det)
and [recognizer](https://huggingface.co/PaddlePaddle/PP-OCRv5_mobile_rec) under
the [Apache License 2.0](Apache-2.0.txt).

[nihui/ncnn-android-ppocrv5 at a78a045](https://github.com/nihui/ncnn-android-ppocrv5/tree/a78a045fc530b93c4cb7449c4f8bd8765159a103)
converted both models to ncnn and enabled dynamic input shapes. Pixyank
ships the converted `.param` and `.bin` files unchanged.

The helper embeds the [character dictionary](https://github.com/nihui/ncnn-android-ppocrv5/blob/a78a045fc530b93c4cb7449c4f8bd8765159a103/app/src/main/jni/ppocrv5_dict.h)
under the [BSD 3-Clause license](PP-OCRv5-dictionary.txt).

## Libraries and fallback engine

- [ncnn 20250503](https://github.com/Tencent/ncnn/tree/20250503) — [BSD 3-Clause and bundled component notices](ncnn.txt)
- [OpenCV](https://opencv.org/license/), [Tesseract](https://github.com/tesseract-ocr/tesseract)
  and its [English data](https://github.com/tesseract-ocr/tessdata/tree/4.1.0) — [Apache License 2.0](Apache-2.0.txt)
