#!/bin/bash

# 进入项目根目录
cd "$(dirname "$0")/../.."

./document/build/build_npc.mac.sh
./document/build/build_gate.mac.sh