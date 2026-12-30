// Copyright 2026 Tencent
// SPDX-License-Identifier: BSD-3-Clause

#ifndef VOXFLOW_NCNN_QWEN35_LAYERS_H_
#define VOXFLOW_NCNN_QWEN35_LAYERS_H_

#include "net.h"

namespace voxflow_qwen {

void register_safe_wq_gemm_layer(ncnn::Net& net);
void register_qwen35_custom_layers(ncnn::Net& net);

}

#endif
