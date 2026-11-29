#pragma once

#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#include <objbase.h>
#include <oleauto.h>

#include <cstddef>
#include <utility>

namespace luma {

template <typename T>
class ComPtr {
public:
    ComPtr() noexcept = default;
    ComPtr(std::nullptr_t) noexcept {}

    explicit ComPtr(T* ptr) noexcept : ptr_(ptr) {
        if (ptr_) ptr_->AddRef();
    }

    ComPtr(const ComPtr& other) noexcept : ptr_(other.ptr_) {
        if (ptr_) ptr_->AddRef();
    }

    ComPtr(ComPtr&& other) noexcept : ptr_(other.ptr_) {
        other.ptr_ = nullptr;
    }

    ~ComPtr() {
        Reset();
    }

    ComPtr& operator=(std::nullptr_t) noexcept {
        Reset();
        return *this;
    }

    ComPtr& operator=(const ComPtr& other) noexcept {
        if (this != &other) {
            ComPtr tmp(other);
            Swap(tmp);
        }
        return *this;
    }

    ComPtr& operator=(ComPtr&& other) noexcept {
        if (this != &other) {
            Reset();
            ptr_ = other.ptr_;
            other.ptr_ = nullptr;
        }
        return *this;
    }

    void Reset() noexcept {
        if (ptr_) {
            ptr_->Release();
            ptr_ = nullptr;
        }
    }

    void Attach(T* ptr) noexcept {
        Reset();
        ptr_ = ptr;
    }

    T* Detach() noexcept {
        T* tmp = ptr_;
        ptr_ = nullptr;
        return tmp;
    }

    void Swap(ComPtr& other) noexcept {
        std::swap(ptr_, other.ptr_);
    }

    T* Get() const noexcept { return ptr_; }
    T* operator->() const noexcept { return ptr_; }
    explicit operator bool() const noexcept { return ptr_ != nullptr; }

    T** GetAddressOf() noexcept { return &ptr_; }
    T** ReleaseAndGetAddressOf() noexcept {
        Reset();
        return &ptr_;
    }

    void** VoidAddressOf() noexcept {
        return reinterpret_cast<void**>(&ptr_);
    }

    void** ReleaseAndVoidAddressOf() noexcept {
        Reset();
        return reinterpret_cast<void**>(&ptr_);
    }

    template <typename U>
    HRESULT As(ComPtr<U>* out) const noexcept {
        if (!ptr_ || !out) return E_POINTER;
        return ptr_->QueryInterface(__uuidof(U), out->ReleaseAndVoidAddressOf());
    }

private:
    T* ptr_ = nullptr;
};

class ComInitGuard {
public:
    explicit ComInitGuard(DWORD coInit = COINIT_APARTMENTTHREADED) noexcept {
        hr_ = CoInitializeEx(nullptr, coInit);
        shouldUninit_ = (hr_ == S_OK || hr_ == S_FALSE);
    }

    ~ComInitGuard() {
        if (shouldUninit_) {
            CoUninitialize();
        }
    }

    ComInitGuard(const ComInitGuard&) = delete;
    ComInitGuard& operator=(const ComInitGuard&) = delete;

    HRESULT Result() const noexcept { return hr_; }
    bool Succeeded() const noexcept { return SUCCEEDED(hr_); }

private:
    HRESULT hr_ = E_FAIL;
    bool shouldUninit_ = false;
};

class BstrGuard {
public:
    BstrGuard() noexcept = default;
    explicit BstrGuard(const wchar_t* str) noexcept {
        if (str) {
            bstr_ = SysAllocString(str);
        }
    }
    ~BstrGuard() {
        Reset();
    }

    BstrGuard(const BstrGuard&) = delete;
    BstrGuard& operator=(const BstrGuard&) = delete;

    BstrGuard(BstrGuard&& other) noexcept : bstr_(other.bstr_) {
        other.bstr_ = nullptr;
    }

    BstrGuard& operator=(BstrGuard&& other) noexcept {
        if (this != &other) {
            Reset();
            bstr_ = other.bstr_;
            other.bstr_ = nullptr;
        }
        return *this;
    }

    void Reset(const wchar_t* str = nullptr) noexcept {
        if (bstr_) {
            SysFreeString(bstr_);
            bstr_ = nullptr;
        }
        if (str) {
            bstr_ = SysAllocString(str);
        }
    }

    BSTR Get() const noexcept { return bstr_; }
    operator BSTR() const noexcept { return bstr_; }
    explicit operator bool() const noexcept { return bstr_ != nullptr; }

private:
    BSTR bstr_ = nullptr;
};

class VariantGuard {
public:
    VariantGuard() noexcept { VariantInit(&var_); }
    ~VariantGuard() { Clear(); }

    VariantGuard(const VariantGuard&) = delete;
    VariantGuard& operator=(const VariantGuard&) = delete;

    void Clear() noexcept {
        VariantClear(&var_);
    }

    VARIANT* Put() noexcept {
        Clear();
        return &var_;
    }

    VARIANT* operator&() noexcept { return &var_; }
    const VARIANT* operator&() const noexcept { return &var_; }
    VARIANT& Get() noexcept { return var_; }
    const VARIANT& Get() const noexcept { return var_; }

private:
    VARIANT var_{};
};

} // namespace luma
