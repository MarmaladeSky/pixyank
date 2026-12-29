# Third-party OCR notices

## PP-OCRv5 Mobile

PaddlePaddle publishes the [detector](https://huggingface.co/PaddlePaddle/PP-OCRv5_mobile_det)
and [recognizer](https://huggingface.co/PaddlePaddle/PP-OCRv5_mobile_rec) under
the [Apache License 2.0](Apache-2.0.txt).

Pixyank packages the ncnn conversions from
[nihui/ncnn-android-ppocrv5 at a78a045](https://github.com/nihui/ncnn-android-ppocrv5/tree/a78a045fc530b93c4cb7449c4f8bd8765159a103).
That project converted the models and modified them to accept dynamic input
shapes. Pixyank ships its `PP_OCRv5_mobile_det` and `PP_OCRv5_mobile_rec`
`.param` and `.bin` files unchanged.

The helper compiles in the character dictionary from
[`ppocrv5_dict.h`](https://github.com/nihui/ncnn-android-ppocrv5/blob/a78a045fc530b93c4cb7449c4f8bd8765159a103/app/src/main/jni/ppocrv5_dict.h).
See the [dictionary copyright and BSD 3-Clause license](PP-OCRv5-dictionary.txt).

## Libraries and fallback engine

- [ncnn](https://github.com/Tencent/ncnn/tree/20250503) provides neural network
  inference. Its [license file](ncnn.txt) includes the BSD 3-Clause terms and
  notices for components distributed with ncnn.
- [OpenCV](https://opencv.org/license/) provides image processing under the
  [Apache License 2.0](Apache-2.0.txt).
- [Tesseract](https://github.com/tesseract-ocr/tesseract) and its
  [English language data](https://github.com/tesseract-ocr/tessdata/tree/4.1.0)
  provide fallback recognition under the [Apache License 2.0](Apache-2.0.txt).
