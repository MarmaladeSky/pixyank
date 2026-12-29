// SPDX-License-Identifier: GPL-3.0-or-later

// Private helper. Read one native RGBA frame and emit TSV followed by Tesseract-style symbol boxes.
#include <gpu.h>
#include <net.h>
#include <opencv2/imgproc.hpp>
#include "ppocrv5_dict.h"
#include <algorithm>
#include <cmath>
#include <thread>
#include <cstdlib>
#include <iostream>
#include <iterator>
#include <stdexcept>
#include <string>

namespace {

struct Symbol {
    const char* text;
    int center;
};

using Line = std::vector<Symbol>;

int select_gpu();
void load(ncnn::Net& net, int gpu, std::string name, int threads);
std::vector<cv::Rect> detect(const ncnn::Net& net, const cv::Mat& frame);
Line recognize(const ncnn::Net& net, const cv::Mat& line);
ncnn::Mat infer(const ncnn::Net& net, const ncnn::Mat& input, const char* output_name = "out0");

} // namespace

int main(int argc, char** argv) try {
    if (argc != 3) return 2;
    int w = std::stoi(argv[1]), h = std::stoi(argv[2]);
    const int workers = std::clamp(int(std::thread::hardware_concurrency()), 1, 6);
    cv::setNumThreads(workers);
    int gpu = std::getenv("PIXYANK_NCNN_CPU") ? -1 : select_gpu();
    cv::Mat frame(h, w, CV_8UC4);
    if (!std::cin.read(reinterpret_cast<char*>(frame.data), frame.total() * 4)) return 2;
    ncnn::Net detector, recognizer;
    load(detector, gpu, "det", workers);
    auto lines = detect(detector, frame);
    // Keep small independent crops on the CPU to avoid a Vulkan round trip per line.
    std::vector<Line> texts(lines.size());
    if (!lines.empty()) load(recognizer, -1, "rec", 1);
    cv::parallel_for_(cv::Range(0, int(lines.size())), [&](cv::Range range) {
        for (int i = range.start; i < range.end; ++i)
            texts[i] = recognize(recognizer, frame(lines[i]));
    });
    std::cout << "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n";
    int id = 0;
    for (size_t i = 0; i < lines.size(); ++i) {
        auto r = lines[i];
        const auto& text = texts[i];
        if (text.empty()) continue;
        std::cout << "5\t1\t" << ++id << "\t1\t1\t1\t" << r.x << '\t' << r.y << '\t'
                  << r.width << '\t' << r.height << "\t-1\t";
        for (auto symbol : text) std::cout << symbol.text;
        std::cout << '\n';
    }
    // Approximate glyph edges halfway between adjacent CTC emissions.
    // The makebox format measures y from the bottom of the image.
    for (size_t i = 0; i < lines.size(); ++i) {
        auto r = lines[i];
        const auto& text = texts[i];
        int left = r.x;
        for (size_t j = 0; j < text.size(); ++j) {
            int right = j + 1 == text.size() ? r.x + r.width
                : r.x + (text[j].center + text[j + 1].center) / 2;
            if (*text[j].text != ' ')
                std::cout << text[j].text << ' ' << left << ' ' << h - r.br().y
                          << ' ' << right << ' ' << h - r.y << " 0\n";
            left = right;
        }
    }
    return 0;
} catch (const std::exception& e) {
    std::cerr << "pixyank: PP-OCRv5: " << e.what() << '\n';
    return 1;
}

namespace {

int select_gpu() {
    if (ncnn::create_gpu_instance() == 0) {
        for (int i = 0; i < ncnn::get_gpu_count(); ++i) {
            const auto& info = ncnn::get_gpu_info(i);
            // Exclude CPU Vulkan implementations such as lavapipe.
            if (info.type() != 3 && ncnn::get_gpu_device(i)) {
                return i;
            }
        }
    }
    throw std::runtime_error("no usable Vulkan GPU");
}

void load(ncnn::Net& net, int gpu, std::string name, int threads) {
    net.opt.num_threads = threads;
    net.opt.use_vulkan_compute = gpu >= 0;
    if (gpu >= 0) net.set_vulkan_device(gpu);
    auto path = std::string(MODELS) + "/PP_OCRv5_mobile_" + name + ".ncnn.";
    if (net.load_param((path + "param").c_str()) || net.load_model((path + "bin").c_str()))
        throw std::runtime_error("could not load " + name);
    if (gpu >= 0 && !net.opt.use_vulkan_compute)
        throw std::runtime_error("Vulkan disabled by ncnn");
}

std::vector<cv::Rect> detect(const ncnn::Net& net, const cv::Mat& frame) {
    // Limit detection cost. Recognition still uses native-resolution crops.
    double scale = std::min(1., 1440. / std::max(frame.cols, frame.rows));
    auto align = [scale](int n) { return 32 * int(std::ceil(n * scale / 32)); };
    int w = align(frame.cols), h = align(frame.rows);
    auto input = ncnn::Mat::from_pixels_resize(frame.data, ncnn::Mat::PIXEL_RGBA2BGR,
                                              frame.cols, frame.rows, w, h);
    const float mean[] = {123.675f, 116.28f, 103.53f};
    const float norm[] = {1.f / 58.395f, 1.f / 57.12f, 1.f / 57.375f};
    input.substract_mean_normalize(mean, norm);
    auto out = infer(net, input);
    if (out.w != w || out.h != h || out.c != 1)
        throw std::runtime_error("unexpected detector output");
    cv::Mat scores(h, w, CV_32F, out.data);
    cv::Mat mask = scores > 0.3;
    std::vector<std::vector<cv::Point>> contours;
    cv::findContours(mask, contours, cv::RETR_EXTERNAL, cv::CHAIN_APPROX_SIMPLE);
    std::vector<cv::Rect> lines;
    for (const auto& contour : contours) {
        auto r = cv::boundingRect(contour);
        if (r.height < 3 || r.width < 3 || cv::mean(scores(r), mask(r))[0] < 0.6) continue;
        // Expand the detector's shrunken text core before recognizing the crop.
        int pad = r.height / 2;
        cv::Rect line((r.x - pad) * frame.cols / w, (r.y - pad) * frame.rows / h,
                      (r.width + 2 * pad) * frame.cols / w, (r.height + 2 * pad) * frame.rows / h);
        line &= cv::Rect({}, frame.size());
        if (!line.empty()) lines.push_back(line);
    }
    return lines;
}

Line recognize(const ncnn::Net& net, const cv::Mat& line) {
    int width = std::clamp(48 * line.cols / line.rows, 32, 2048);
    auto input = ncnn::Mat::from_pixels_resize(line.data, ncnn::Mat::PIXEL_RGBA2BGR,
                                              line.cols, line.rows, int(line.step), width, 48);
    const float mean[] = {127.5f, 127.5f, 127.5f};
    const float norm[] = {1.f / 127.5f, 1.f / 127.5f, 1.f / 127.5f};
    input.substract_mean_normalize(mean, norm);
    // Blob 231 is the classifier output in the pinned mobile model.
    // Greedy CTC only needs the argmax, which softmax preserves.
    auto out = infer(net, input, "231");
    if (out.c != 1 || out.w < 2 || size_t(out.w) > std::size(character_dict) + 2)
        throw std::runtime_error("unexpected recognizer output");

    // CTC decoding. A blank separates repeated characters.
    Line text;
    cv::Mat logits(out.h, out.w, CV_32F, out.data);
    int previous = 0;
    for (int i = 0; i < out.h; ++i) {
        cv::Point best;
        cv::minMaxLoc(logits.row(i), nullptr, nullptr, nullptr, &best);
        int id = best.x;
        if (id && id != previous)
            text.push_back({size_t(id) <= std::size(character_dict) ? character_dict[id - 1] : " ",
                            (2 * i + 1) * line.cols / (2 * out.h)});
        previous = id;
    }
    return text;
}

ncnn::Mat infer(const ncnn::Net& net, const ncnn::Mat& input, const char* output_name) {
    auto ex = net.create_extractor();
    ncnn::Mat output;
    if (ex.input("in0", input) || ex.extract(output_name, output) || output.empty())
        throw std::runtime_error("inference failed");
    return output;
}

} // namespace
